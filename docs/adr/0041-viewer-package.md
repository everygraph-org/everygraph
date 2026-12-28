# ADR 0041 — The viewer package and its checks

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D36
- **Date:** 2026-12-27

## Context

The map is drawn by a viewer of our own, in WebGL 2, with no dependency
([ADR 0018](0018-data-tiles.md)). Links have the same rank as nodes, at every zoom
([ADR 0040](0040-every-link-has-one-mark.md)). The repository has no TypeScript package and
no check that opens a browser. #71 writes the first version, and it is the product's, not a
trial: #72, #73, #1032 and #1061 build on it, so the parts and the borders between them are
decided before the code.

Two things shape the drawing. A region's tint is see-through, and so is a disc for the links
that pass under it. And ink never adds up: where two lines cross, the stronger one is seen.

## Decision

### 1. The package

- **`viewer/`**, npm name `@everygraph/viewer`, `"private": true` until the release (#105).
  Its licence is that of the code, with the fonts' OFL-1.1.
- **It builds two files:** `viewer.js`, one ES module, and `viewer.html`, one page that holds
  everything and also opens from a disk. Nobody needs a build step to use them.
- **No runtime dependency.** These count as one: an entry in `dependencies`,
  `peerDependencies` or `optionalDependencies`; an import that stays in a built file; a
  script, style, font or worker that a built file loads from another origin; code copied from
  a package. The browser's own functions do not count: gzip is `DecompressionStream`, workers
  start from a `Blob` that the file holds. `design/system/` is ours and is built in.
- **The fonts** are Inter and JetBrains Mono Regular, whole, because the builder computes the
  boxes of the labels from their widths (#69). They are 445 KB; `viewer.html` holds them with
  their licence texts, and the module has them beside it. The size of the code and that of the
  fonts are printed apart.
- **It lives in a shadow root** from the first version, so that the style of a page cannot
  break it and #1032 adds only the element. `tokens.css` gets `:host` beside `:root`, and the
  fonts are registered with the document, since a shadow root cannot declare one.

### 2. The tools

Four development packages, exact versions, a lock file, `npm ci --ignore-scripts`. With what
they need, nine packages and 67 MB, all MIT or Apache-2.0.

| Tool | Version | Licence | For |
|---|---|---|---|
| `typescript` | 7.1.2 | Apache-2.0 | types only: `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, no unused name, `erasableSyntaxOnly`; it writes no file |
| `esbuild` | 0.28.2 | MIT | the two files; its list of what it bundled gives the imports and the sizes |
| `@playwright/test` | 1.66.1 | Apache-2.0 | the tests in a browser |
| `@types/node` | 26.6.12 | MIT | the types of the scripts and the tests |

- **Node runs our TypeScript as it is**, scripts and unit tests (`node --test`), since it
  removes the types itself: stable from 24.12, which is the least that `engines` allows. The
  hosted job takes Node 26, as this host.
- **Not taken:** a second test runner, a framework, a linter, a formatter. A fifth package is
  an amendment of this table. #77 will ask for one: axe-core is MPL-2.0, which `deny.toml`
  allows by name only.

### 3. Browsers and renderers

| Run | Browser | Renderer | Where |
|---|---|---|---|
| `chromium` | Chrome Headless Shell 161.0.8219.4 | SwiftShader: `--use-angle=swiftshader --enable-unsafe-swiftshader` | gate and hosted |
| `firefox` | Firefox 162.0.1, headless, with a display from Xvfb | Mesa llvmpipe, chosen by name (`__GLX_VENDOR_LIBRARY_NAME=mesa`, `__EGL_VENDOR_LIBRARY_FILENAMES`, `LIBGL_ALWAYS_SOFTWARE=1`); `webgl.force-enabled` | gate and hosted |
| no WebGL 2 | both | `--disable-3d-apis`; `webgl.disabled` | with each |

- They are the builds that Playwright 1.66.1 pins: 292 MB and 322 MB unpacked. The flags are
  always given, although this Chromium takes SwiftShader without them: Chromium calls that
  fallback deprecated.
- **Firefox needs a display** for WebGL, also headless. `viewer/check.sh` takes the Xvfb of the
  `PATH`, which the hosted runner has, else the one in `xvfb/` beside the browsers, where
  Debian's package is unpacked without root. Only when it finds none is the step skipped with
  its reason, as the 32-bit tests are; the hosted job fails on a skipped step.
- **Firefox is told to give WebGL without asking** (`webgl.force-enabled`). As it starts, a helper
  process, `gfxtest`, tells it the renderer. When that fails or takes more than 4 s, Firefox
  refuses WebGL 2 for as long as it runs (`widget/gtk/GfxInfo.cpp`, `GFX_TEST_TIMEOUT`; the
  console says "AllowWebgl2:false"). This happened on the hosted runner. The preference leaves
  that answer out, and the renderer is the same.
- **Every test runs on a software renderer**, so what is decided for one (§ 6) is what a test
  sees by default. A test of the other path gives the renderer another name in the page; it does
  not need a GPU.
- **A software renderer is known by its name** (SwiftShader, llvmpipe, softpipe, Microsoft
  Basic Render). `failIfMajorPerformanceCaveat` does not tell: both browsers gave a context.
- The RTX 4090 (`--use-angle=gl-egl --ignore-gpu-blocklist`) and frame times are #77's;
  WebKit is #77's or #726's.

### 4. The checks, and where their results go

- **One script, `viewer/check.sh`,** in this order: install, types, borders between modules
  (§ 5), fixtures, unit tests, build, what is built (no import, no loaded address, no word of one
  field, the sizes), browser tests in Chromium. `viewer/check.sh firefox` runs the browser
  tests in Firefox.
- **The gate** has a lane `viewer` with these two steps, in `merge` and `full`. In `merge`
  they run only when the change reaches `viewer/`, `design/system/`,
  `crates/everygraph-map/`, `docs/spec/egmap.md` or `tools/egmap.py`. A change of `viewer/`
  runs no Rust test: `tools/changed_crates.py` learns that it belongs to no crate.
- **The hosted CI** has a workflow of its own, `viewer.yml`, on a pull request and a push to
  `dev` that reach the same paths. It runs the gate's two steps, so a failure is reproduced
  here by the same command. It is not a job of `ci.yml`, which runs on no pull request and
  skips a change of `design/`. So `main` does not wait for it, as it does not for `docs.yml`.
- **Results.** The log of the gate has one line for each test and the sizes. On a failure the
  trace and the picture are in `viewer/out/`, which git ignores; the hosted job keeps it as an
  artifact. Nothing is committed; the sizes go into the pull request.
- **The browsers** are in `$PLAYWRIGHT_BROWSERS_PATH`, by default
  `$EVERYGRAPH_SCRATCH/playwright`, else `viewer/.browsers/`, which git ignores. One copy
  serves every worktree. A test's server binds to 127.0.0.1.
- **The maps** are the fixtures of `everygraph-map`, written by its example `egmap_sample`, as
  `tools/check_egmap_readers.py` does. None is committed: a copy would drift from the format.
- **No picture is compared with a stored one.** Letters and edges differ between machines. A
  test reads pixels at places that it computes, and asks the picking buffer.

### 5. The modules

Each is a directory of `viewer/src/`. A check reads every import, and one that this table does
not have fails.

| Module | Does | May import |
|---|---|---|
| `format` | bytes to values: header, directories, tables, metadata, tiles, chunks; every size checked first (`egmap.md` § 9) | nothing |
| `source` | the data source: its questions, the static file that answers them, the two ways to read bytes, the cache that joins those who ask for one thing | `format` |
| `view` | the view state, the camera, the flight from one view to another | nothing |
| `load` | the tiles that a view needs: ask, join, cancel, decode in workers, keep | `format`, `source`, `view` |
| `links` | which lines, from which zoom; what the links of one thing lead to; what is left out (`egmap.md` § 3.8) | `format`, `source` |
| `scene` | the pure function from the state and the loaded data to the lists to draw | `format`, `view`, `links` |
| `draw` | WebGL 2, the canvas of the labels, picking; the one module that knows WebGL | `scene`, `view` |
| `core` | joins them: the clock, the size, the events, the handle of § 7 | all above |
| `tools` | what stands on the map or beside it, one file each: gestures, caption, notices, the panel of the connections | the types of `core`, `view`, `source` |
| `page` | the module's exports, the page, and what stands there when no map can be drawn | `format`, `source`, `view`, `load`, `links`, `core`, `tools` |

Every sentence that the viewer shows is in one file, `words.ts`, which any module may import.

**The map lives in a shadow root,** so that the styles of a page that holds it and its own do
not meet. The build puts `tokens.css` in it with `:host` for `:root`: the tokens have one
source. The fonts are the document's, since a shadow root cannot have its own.

### 6. From the file to the screen

**The reader** is `format` under `source`. An open source has `about`, the checked head and
metadata, and answers two questions: `tile(z, x, y)` and `values(array, from, to)`. Each takes
a signal that cancels it. The static file answers them over byte ranges, read by HTTP or from
a `File`. The live engine (#74) is another source with the same three and its own beside them.

- A row of a matrix, of the outer rows or of the adjacency is `values` between two offsets,
  so the arrays of the links are read as every other array, a chunk at a time. An amount is a
  `bigint`, or a binary64 when the measure's type is `float64`.
- Every answer by HTTP must be a 206 of the range asked, with the length, the `ETag` and the
  `Last-Modified` of the first; a page of any origin may read the last one. A server without
  ranges and a file that changed are errors with names.
- **No request goes through the cache of the browser.** With it, Chromium sends the requests for
  one URL one after the other. Measured on maps of three real graphs, by HTTP/1.1 with 200 ms
  for each answer: without it the first view is whole after 1.3 s and not 1.9 to 2.3 s, and a
  step to zoom 6 after 0.5 s and not 1.6 to 2.5 s. The price is that a second visit costs as much
  as the first, 1.3 s and not 0.7 s, where the server lets the browser keep the file.
- Ranges that touch and are asked for together are one request, of at most 1 MiB, since it
  answers nobody before all of it is there. So a file opens with two: its first 16 KiB, then its
  second-level tables with its metadata, which the writer puts last. The index of an array is
  read 1,024 entries at a time and kept, as a chunk is.
- Those who ask for one thing at once, a tile, a chunk or a joined range, share one load. Each
  leaves by its own signal, at once; the load stops when the last has gone.
- The source keeps what it decoded: tiles, and apart from them chunks and leaves.
- **At most 8 chunks are read and decoded at once, and 8 leaves;** the others wait their turn.
  Where a view finds its values is said by the file, and one of 2 MiB may have 1,500 chunks that
  decode to 1 MiB each. The two have turns apart, so that no tile waits for a chunk. One that
  nobody needs any more leaves the line, or gives its turn back. How many tiles are read at once
  is said by the size of the screen.
- **A request ends when the server has sent nothing at all for a minute.** The browsers do not end
  it: Chromium and Firefox still waited after 21 minutes, for an answer that never began and for
  one that stopped half way. So a server is waited for while anything arrives, for this request
  or for another, and else for a minute, also for its first byte. The minute is six beats of ten
  seconds with nothing in between: a page that slept wakes with one beat, which may come before
  the answer.
- A browser decodes all that it was given before the reader can stop it. So the decoder gets
  4 KiB at a time, and only when it asks: they make 4 MiB at most.
- **What the lines need is asked for together.** A server takes longer to answer than to send. So
  the first chunk and the index of each list are read beside the first tile, a search among the
  parents reads three chunks at once, and the parts of a region that do not depend on each other
  are one turn. From a view to its lines there are then four or five steps: parents, regions,
  offsets, entries. Lines are read for the area of the goal alone, and the lines of the view before
  stay, as known, until its tiles go. Before a band gives way, the regions under it are looked at by
  depth, up to the first that is closed at this zoom.
- The metadata has a small JSON reader of its own: `JSON.parse` keeps the last of two equal
  keys, rounds an integer above 2^53, and may build a tree of more than 100 MiB
  (`egmap.md` § 9). This one checks the text in place, and builds a value only when a rule
  asks for it.
- A size or a place above 2^53 is a rounded number. It is past every file, so it is refused as
  the exact one is; the count of tiles that the header gives is only shown. The ids of a
  directory are exact.
- The version of the section table comes before every other rule of the file, and that of a
  tile before every other rule of the tile. A map of another format is an error of its own
  name with the number found, so the page can say it (`egmap.md` § 8).
- The reader is held to the bounds of `egmap.md` § 9, not to the whole-file check. What a value
  of an array means is not checked: who uses it as an index, a length or a step tests it first.

**The loader.**

- **The whole source runs in one worker**: requests, decoding, checks and caches. The page gets
  a copy of a tile, since the source keeps its own for the next question. The copy costs little:
  0.07 ms for the largest of 1,075 tiles of three real graphs (831 entities, 37 KB; Chromium, this
  host), and near half of that for the strings, which cannot be moved. The questions of one turn
  go there in one message, so that ranges that touch are still one request.
- **The zoom of the tiles is the nearest whole zoom** to that of the view, at most the file's
  last. A tile is then 181 to 362 px wide.
- **Only the goal is fetched.** The state holds the view and, during a flight, the view where
  it ends. The loader asks for the tiles of the goal alone, those at the centre first, and
  cancels a request when no tile in it is wanted any more.
- **Meanwhile the nearest ancestor in the cache stands in.** The map has its top tile before it
  is shown and never drops it, so there always is one, and what was drawn before stays until the
  view is whole.
  `map.shown` says `isSettled` when every tile of the view is there or failed; the caption says
  "loading" until then, and names a failure. The next view asks for what failed again.
- **Where the map has no tile** (`egmap.md` § 3.5), the nearest one above is that of the place,
  one copy for all the places under it. An entity that this one and a deeper tile beside it both
  have is drawn once.
- **Which region is in which** is the array `regions.parent`, read for the regions that the
  tiles name and kept apart from them: a tile gives a depth and no parent. The first of them are
  asked for beside the top tile, which saves one answer of the server or none. A picture does not
  wait for it: without it a region opens with its first node, and with it with its first part.
  The way up is read to its end before the next picture. A way of more than 255 steps, or a
  parent that does not come before its child, is damage: the way ends there, and the caption
  says what it says of a damaged tile. The page holds at most twice 1,048,576 regions of the
  tree, whatever the file says and however the view moves. A map of which one picture needs more
  than 1,048,576 is drawn without its tree from then on, and the caption says the same. One way
  up is read at a time, that of the last picture: what only the picture before needed is left.
- **The opening has a limit of 30 s,** up to the top tile. A server that is silent for so long
  is said to be. After it only silence has one: what is there can be used, and the caption says
  "loading" until the requests end, and then that a part of the map could not be loaded.
- **What could not be fetched is asked for again after 1, 4 and 16 seconds,** and then no more.
  The first wait is for a network that has just come back: in Chromium the page may hear of it
  before a request can go out. The last is for a server that starts again. A move asks at once
  for the tiles that it needs; the parents of regions that are missing alone wait for other tiles
  or for a try. The count begins again with a move and each time that the page is seen or online
  again (`visibilitychange`, `online`). A browser promises neither event after a sleep, and one that
  is online may still not reach the server (HTML Standard, "Page visibility" and "Browser state").
  The caption says that a part is missing until it is there, also during a try.
- **What a new request cannot change is not tried again:** a damaged part, a file that is not
  there (404) or is another one now. A view of other tiles asks for all it needs but the damaged
  parents. An answer 5xx, 408 or 429 may pass, as no answer does.
- The caches count what a decoded tile holds, its strings too, and at least 1 KiB for each, and
  drop what was used longest ago; the tiles of the view stay. Together they take 1/64 of
  the memory that the browser reports: three quarters for the source, of which three quarters
  for tiles and the rest for chunks, and one quarter for the tiles that stand in. Firefox and
  Safari report none: then it is as for 4 GB, so 48 MiB and 16 MiB. #77 measures these numbers.
- **The first view has the whole map.** It is computed from the top tile, which every map has.

**The scene** is a pure function: tiles, figures of the map, parents, lines → lists of typed
arrays, one array for each channel (place, zooms, look). It is made again when the tiles, the
parents or the lines change (#72 adds the colours), not when the view or the
pointer moves: the camera and the tokens are uniforms. The centre is given in two binary32 parts,
so a pan is smooth at zoom 16. Its work grows with the number of entities, and not with their
square, whatever a file says (`egmap.md` § 9): the page has one thread for it and the pointer.

- **A list is for the view, not for a tile.** A disc that lies in four tiles must be drawn
  once, since it is see-through; so entities are joined by id.
- **The fade of discs, outlines and lines is a function of the zoom, not of time.** An entity of
  `zmin` k goes from 0 at k − ½ to full at k. So at a whole zoom the screen has exactly what the
  tiles say, and nothing jumps when the tiles change.
- **At rest a label is there or it is not.** The labels at zoom z are those of the last quarter,
  `⌊4z⌋` (`egmap.md` § 3.4), whole, each in one place, since a box that fits at one may lie on
  another before it. When the quarter changes, a label that comes, goes, moves from the centre to the
  top or gets a line does it in 190 ms (`--dur-base`), the one form over the other; with
  `prefers-reduced-motion` at once. The picture at rest follows from the zoom alone, and that is
  the one that an export or a test takes. While labels change, only their canvas is drawn.
- **The name of a region ends with its outline,** if not before: for a subdivision, a region of
  one node and one of every node, at the zoom of its first node, which the tile says. So the
  outline goes while the node comes, and a graph that is not empty never has an empty canvas. A
  pointer over a subdivision brings back the outline alone. That of a subdivision with bands stays
  until the last of them has given way: the rule of the lines says when, with its lines. Where a
  line lit by the pointer ends at a region without an outline, that region has a ring, as the one
  under the pointer.
- **A line is never wider than its writer counted.** The viewer counts the room of each line by the
  writer's rule (`docs/spec/egmap.md` § 3.4), and draws the line narrower where the browser gives it
  more (the last argument of `fillText`), else it lies on its neighbours. A character that the
  shipped fonts do not have comes from the system, at any width: the file counts 1 em, an emoji
  takes 1.25. A figure is drawn in the font of figures, and such a character in it is wider still
  than the 0.6 em that each one has there. `design/system/tools/widths.mjs` writes the widths of the
  font for the builder and for the viewer, and the hosted check refuses one that is out of date.
  They are 4 KB of `viewer.js` with gzip. *Not taken:* which characters the font has, without their
  widths, is 0.4 KB; but then a measure in the browser is the count, and a system that rounds each
  width to a pixel gives another one than the file.
- **Before zoom 0 labels may be left out.** An element narrower than about 320 px has the whole
  map there, and the places of the file have room from zoom 0 on. Of two labels that would lie on
  each other, the later one in the order of the file's writer is not drawn.
- **The name of a node** stands below its disc. Up to a quarter that the tile says it may be over
  the disc instead, on a box in the colour of the canvas, where it may hide nodes without a
  name. The pointer still reaches them, and the one under it is seen above the box.
- **The filter** (#72) is one value for each instance and a range with soft ends, as a uniform.
- **The nodes are in the order of their importance:** by `zmin`, degree, then id. The scene is
  the same on every renderer.

**The renderer** draws the lists in this order:

| Step | Into | What |
|---|---|---|
| 1. for each depth d, from the root | `ground` and `ink` at once | the discs of depth d; then the links whose parent has depth d |
| 2. | `ink` | the links between nodes of two leaves |
| 3. | screen | `ground`, with the colour of the ink over it by the value of `ink` |
| 4. the lit pass | `ink`, cleared; then screen | the links of what is selected, else of what is under the pointer, above the discs; step 3 then takes 30 % of its ink |
| 5. | screen | nodes, loops, the rings of what is selected or under the pointer and at the ends of the lit lines |
| 6. | a 2D canvas above | labels; markers on the border, the amounts of the eight strongest lit lines |

- **A selection has its lines while the pointer moves,** and the pointer then only puts a ring
  around what is under it. So one can go to the end of a line without losing it.
- **The least ink** is a number that `draw` computes from the tokens: that of 3:1 on the canvas, 37 %
  in the dark theme and 50 % in the light one. Lit lines start there, and with
  `prefers-contrast: more` every line does, also those that the lit ones take back.
- **The amounts and the markers have their places before the labels,** and a label that would lie
  on one is not drawn. An amount moves inside the disc of its end, and never out of the view.

- **Two buffers make the rules exact.** `ground` is the colour of the discs; `ink` is one
  number for each pixel. A line writes its ink in place of what is there, and 0 in its halo of
  1.5 px. A disc multiplies the ink under it by ¼, and its outline by 0. So ink never adds up,
  whatever the tint below, and one blend function serves all. A disc inside another lets ¼ of
  ¼ through. A disc that covers the view has no tint and lets all through; it gets there
  gradually, with the zoom.
- **On a software renderer** a view at rest is drawn as on a graphics card, with all that is in
  it. Only while it moves the two buffers have half the size, and of the nodes the first 2,400
  are drawn; nodes and labels stay sharp.
- **A line** is one instance: the two ends (centre, radius, region or node), the bow, the
  width, the ink, the first zoom and the last one (a band gives way to its links), and the
  marks at its ends. The GPU makes the curve and stops it at the discs' edges, which move
  with the zoom. Within a depth the lines go from the weak to the strong. The rule gives the
  lines of one region once; no line depends on the view.
- **Picking** draws the same lists with the same order into one pixel of whole numbers, that of
  the point: a kind and a place in its list. So what is picked is what is seen on top. There a
  line is at least 8 px wide and a node at least 8 px in radius, and of two such nodes the
  nearer edge wins. Labels are boxes and are asked first.
- **Labels are a 2D canvas** (as in sigma.js): the browser shapes the text, and there is no
  atlas of letters to build again after a lost context.
- **A frame is drawn only when** the state, the data or the size changed, on every renderer.
- **Nothing lives only on the GPU.** `draw` can be thrown away and made again from the lists,
  which is what #1032 does. A map that is stopped gives its context back at once: a browser has
  about 16, and takes the oldest one away for the next.

**The view state** is one plain object, replaced and never changed in place:

| Field | From | In the link of a view (#72) |
|---|---|---|
| centre and zoom; the goal of a flight | #71 | the goal |
| what is under the pointer or the focus | #71 | no |
| links: automatic, of the selection, none (`#links=`) | #73 | yes |
| what is selected: one region or one node | #73; #72 makes it a list of clauses | yes |
| their order, measure, least amount, direction | #1061 | yes |
| the colour | #72 | yes |

A field comes with its issue, not before. What is a taste (theme, density, size of the text)
is another object, kept by the browser, and never in a link (ADR 0039).

### 7. The seam for tools and views

A tool, a panel or a view beside the map is a function `(map, place) → stop`. It gets an
element to fill and this handle, and nothing else:

- `map.state`, `map.set(change, "step" | "move")` and `map.on(listener)`. A step is a history
  entry for Back; a move replaces the last one.
- `map.source`: the source of § 6.
- `map.shown`: what the last scene drew, as data. The three amounts of the links; the lines; the
  selection with all that its links lead to, the strongest first, and its markers; and the place
  of each entity and of each text in pixels (for the tag beside the focus and the structure for a
  screen reader, #197).
- `map.called(entity)`: the name, the key, the path and the count of any region or node, also of one
  that no tile here has. `map.overview`: the regions at the top and what joins them. Both are
  undefined until they are known, and then the listeners are called.
- `map.at(x, y)`: the entity there, or none.

A tool never gets the renderer. When it needs something new on the map (a path, a mark), that
is a new field of the state that the scene reads. So #486, #504 and #312 are each one file in
`tools`, with a canvas or elements of their own. Export (#72) is another reader of the scene's
lists.

### 8. How each part is tested

| Part | Test | The truth it is held to |
|---|---|---|
| `format`, `source` | in Node, on every fixture: the dump, value by value; a map, a tile or an array that breaks a rule is refused; tiles, directories, metadata and heads changed at random are refused or read alike | `tools/egmap.py`, written from the specification alone |
| ranges | in Node: each question cancelled at each request it makes; what is too long; what is sent past the range; a file that changes. In both browsers: a server that answers only ranges, and a `File`; one that ignores them; what the browser keeps; parts asked for at once; how much the decoder is given | the log of the server |
| `load` | in Node, with a source that answers when told: joining, cancelling, dropping, the count of what is kept. In a browser: a flight; a server that delays each tile, or is silent; what is left after `stop` | the tiles of the last view, computed in the test; the nearest tile that was sent |
| `view`, `scene` | in Node: at each zoom of a dive the lists equal the tiles; a pan changes no list; the fade is 0, then 1; how often a parent is asked for in a deep tree | the dump of `tools/egmap.py` |
| `links` | shared cases in JSON under `viewer/tests/shared/`, read also by the Rust of #1062; the properties of #73 | a recount by an independent script |
| `draw` | in both browsers: the ink at a crossing, under one disc and under two; the colour of each region and node, the tints and the widths of the outlines; no label outside the room that the file has for it, and in Node the room of a line; the entity at each sampled pixel. Firefox sees no font but the shipped ones there | arithmetic on the fixed list; the dump and `design/system/tokens.css`; a list of texts that a test of the builder is held to as well |
| `core`, `tools` | in both browsers: the caption, the notices, no frame while nothing changes, the smallest maps; a selection's lines, markers and panel; no text on another; no array read whole | the approved words and the dump; the recount of the links; the log of the server |
| the borders, the built files | the checks of § 4, each with a seeded fault | — |

The core takes the rule of the lines as an argument, so the drawing is tested with a fixed list of
lines in its place. The rule gets the source and a function to call. It answers with the lines that it
knows and the zoom at which each region has its last band, says whether more come or why not, and calls when it knows others. A tile has no link
(`egmap.md` § 3.7), so all it needs is in the arrays, which come later.

## Evidence

**A trial on this host** (2026-12-27; Debian 13, Node 26.4.0; the script and its output are in
the pull request of this record). One page draws two crossing lines and two nested discs by
§ 6, reads the pixels back, picks, and starts a worker from a `Blob`.

| Run | WebGL 2 | Ink of the weak line, the strong, the crossing, under a disc, under two |
|---|---|---|
| asked for | | 0.300, 0.800, 0.800, 0.200, 0.050 |
| Chromium, SwiftShader | yes | 0.299, 0.801, 0.801, 0.200, 0.053 |
| Chromium, RTX 4090 | yes | the same |
| Firefox, headless, no display (six settings) | **no** | — |
| Firefox, headless, Xvfb, llvmpipe | yes | the same |
| Chromium `--disable-3d-apis`; Firefox `webgl.disabled` | no, as asked | — |

- In the halo beside the strong line the weak one is gone (the ground's own colour), and a
  disc's outline has the same colour over a line and beside it. The picking buffer (`RG32UI`)
  gave the inner of two discs. All this in each run that had WebGL 2.
- Opened from a disk, a classic worker from a `Blob` starts in both browsers; one of type
  `module` does not in Chromium. So the worker is a classic script.
- With Xvfb and no vendor named, headless Firefox took the NVIDIA driver, also with
  `LIBGL_ALWAYS_SOFTWARE=1`. Hence the names in § 3.
- Xvfb was unpacked from Debian's package into a scratch directory, without root.

**From the documentation, read on the same day.** Node: type stripping is stable since 24.12.
Playwright: headed or not, it runs its own builds of the browsers; it advises against caching
them in CI. Chromium: the automatic fallback to SwiftShader is deprecated. GitHub's image
`ubuntu-24.04` has Xvfb and Node 26.

**The hosted runner** (`ubuntu-24.04`, the first run of `viewer.yml`, 2026-12-27) passes both
steps with nothing installed but the four packages and the two browsers: Firefox has WebGL 2
there with the runner's Xvfb, and the renderer that it names is llvmpipe. The run took 3
minutes.

**The code** as built: 150 KB, 59 KB with gzip, of which 28 KB with gzip came with the lines, the
selection and the panel. The reader is 34 KB, 14 KB with gzip.

**Not measured:** the time to make a scene on a full view; frame times; the size of the
caches.

## Consequences

- `links` knows no pixel but by the scale of the view, and no tile but by what its regions and
  nodes say: what it answers is tested in Node, without a browser.
- A tile has all that its regions need to be drawn, the depth and the covering region too
  (ADR 0043). `regions.disc` has the end of a line whose region no loaded tile holds.
- The nearest whole zoom needs more tiles than the whole zoom below: at most twice as many
  in each direction. The first view of #77 counts them.
- A browser is a dependency of the gate: 614 MB on the disk, once.

**Not taken.**

- *Vite, or a test runner of its own kind*: a server and a plugin system for two files.
- *Drawing each tile apart, cut at its border*: a ring or a halo is cut where it leaves the
  tile, and of the regions that cover a tile only the deepest is in it.
- *Lines blended by opacity*: ink adds up where they cross. *Lines painted opaque in the
  colour of their ground*: right in one region, wrong for a line that crosses several tints.
- *A fade by time for discs and lines*: a flight would show what its zoom does not have. *A fade
  by the zoom for labels*, which was built first: the first view of com-livejournal rests at zoom
  1.8, where names were grey for as long as one looked, and four regions had theirs twice.
- *A limit on the nodes of a view at rest*, 600 on a software renderer, which was built first: at
  zoom 9 roadNet-CA showed 553 of its 3,619 nodes in view, so groups lost their shape and names
  stood on nothing. The pixels and the names set the cost of a frame, not the nodes (the table is
  in the comments of #73), and at rest there is none.
- *Labels by WebGL*: an atlas of letters, or a picture for each text, to gain time that nobody
  has measured yet.

## What would change our mind

- #77 measures that making a scene, or the canvas of the labels, is the longest part of a
  frame: then the lists are kept for each tile, or labels become pictures on the GPU.
- `ink` in 8 bits shows steps on a dark canvas: then it takes 16.

## Closed by

#73 (the layer with the rule), #77 (frame times, caches, GPUs).
