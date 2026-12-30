# ADR 0041: the viewer is one package with no runtime dependency, drawn with WebGL 2

- **Status:** accepted
- **Open:** #77, frame times, the size of the caches, real graphics cards and Safari
- **Open:** #79, a filter

## Context

The map of [ADR 0018](0018-data-tiles.md) needs a viewer that opens from a static page, from a
notebook and from a disk. Regions are see-through, and links have the same rank as nodes
([ADR 0040](0040-every-link-has-one-mark.md)). So the parts of the viewer, the borders between
them and the order of the drawing are decided here.

## Decision

### 1. The package

- `viewer/`, npm name `@everygraph/viewer`, private until the release (#105).
- It builds two files: one ES module, and one page that holds
  everything and opens from a disk. Nobody needs a build step to use them.
- **No runtime dependency:** no entry in `dependencies`, no import that stays in a built file,
  nothing loaded from another origin, no code copied from a package. What the browser has does
  not count.
- The two fonts are shipped whole, because the builder of the map computes the boxes of the
  labels from their widths.
- The map lives in a shadow root, so that its styles and those of the page do not meet. The
  tokens of `design/system/` have one source.

### 2. The tools

Development packages only, at exact versions with a lock file: `typescript` (types only),
`esbuild` (the two files), `@playwright/test` (the tests in a browser), `axe-core` (the rules of
accessibility, in those tests) and `@types/node`. Node
runs the scripts and the unit tests as they are; the least version is in `package.json`. There
is no framework, linter, formatter or second test runner. Another package needs a change of
this record. The licence of `axe-core` is MPL-2.0: no file of it is changed or shipped.

### 3. Browsers and renderers

- Every browser test runs in Chromium and in Firefox, at the builds that Playwright pins, and
  once more in each without WebGL 2.
- **Each runs on a software renderer that is named:** SwiftShader for Chromium, Mesa llvmpipe
  for Firefox. So the same test gives the same pixels on this host and on a hosted runner. With
  no name, headless Firefox took the graphics card.
- Firefox needs a display for WebGL: `viewer/check.sh` finds an Xvfb, or skips the step with its
  reason. It is told to give WebGL without asking (`webgl.force-enabled`), because its own probe
  of the renderer can time out on a hosted runner.
- The viewer knows a software renderer by its name. Neither browser says it in any other way.

### 4. The checks

- `viewer/check.sh` runs them all: types, borders, unit tests, the build, what is built, the
  browser tests. The gate and `.github/workflows/viewer.yml` run the same two steps, so a
  failure is reproduced with one command (`docs/checks.md`).
- The maps of the tests are the fixtures of `everygraph-map`, written when the tests run.
- **No picture is compared with a stored one,** because letters and edges differ between
  machines. A test reads pixels at places that it computes, and asks the picking buffer.
- The reader is held to `tools/egmap.py`, which is written from the specification alone, also on
  every file that the fuzz corpora reach (`tools/check_fuzz_readers.py`).

### 5. The modules

Each is a directory of `viewer/src/`. A check refuses an import that this table does not have.

| Module | Does | May import |
|---|---|---|
| `format` | bytes to values, every size checked first (`docs/spec/egmap.md` § 9) | nothing |
| `source` | the questions that a map answers, the static file behind them, the cache | `format` |
| `view` | the state of the view, the camera, a flight between two views | nothing |
| `load` | the tiles that a view needs: ask, join, cancel, decode in a worker, keep | `format`, `source`, `view` |
| `links` | what the arrays of the file say: which lines, from which zoom, and what is left out (`docs/spec/egmap.md` § 3.8), the tree, the names and the search in them, the colours of a level or a layer | `format`, `source` |
| `scene` | the pure function from the state and the data to the lists to draw | `format`, `view`, `links` |
| `draw` | WebGL 2, the canvas of the labels, picking, and the same lists as the elements of an SVG; the one module that knows WebGL | `scene`, `view` |
| `core` | joins them: the clock, the size, the events, the handle of § 7 | all above |
| `tools` | what stands on the map or beside it, one file each | the types of `core`, `view`, `source` |
| `page` | the exports of the module, the page, the element `<everygraph-map>`, the state in an address, and what stands there when no map can be drawn | `format`, `source`, `view`, `load`, `links`, `core`, `tools` |

Every sentence that the viewer shows is in `words.ts`, which any module may import.

### 6. From the file to the screen

**The source** answers three questions, `tile(z, x, y)`, `values(array, from, to)` and, of a map
that can be searched for its nodes, `find(text, most)`, each with a signal that cancels it. The
static file answers by HTTP ranges or from a `File`. A live engine (#74) is another source with the
same questions.

- An answer must be the range asked, of the same file as the first one. A server without ranges
  and a file that changed are errors with names.
- Ranges that touch and are asked together are one request of at most 1 MiB. Those who ask for
  one thing share one load. At most 8 chunks are decoded at once.
- No request goes through the cache of the browser: Chromium sends the requests for one address
  through it one after the other. The price is that a second visit costs as much as the first.
- The metadata has a small JSON reader of its own. `JSON.parse` rounds an integer above 2^53,
  keeps the last of two equal keys, and has no bound of memory.

**The loader** runs the whole source in one worker.

- Tiles are those of the nearest whole zoom. Only those of the goal of a flight are fetched, the
  centre first. Until they come, the nearest tile above stands in; the top tile is never
  dropped.
- A part that could not be fetched is asked for again after 1, 4 and 16 seconds, and after a
  move. What a new request cannot change, a damaged part or a missing file, is not. The caption
  says that a part is missing until it is there.
- A request ends when the server has sent nothing for a minute, because no browser ends it. The
  opening has a limit of 30 seconds.
- The caches together take 1/64 of the memory that the browser reports, or of 4 GB when it
  reports none.

**The scene** is made again when the data change, not when the view or the pointer moves. Its
work grows with the number of entities, not with their square.

- An entity in several tiles is drawn once, because a disc is see-through.
- **Discs and lines fade by the zoom, not by time,** so a whole zoom shows exactly what the
  tiles say. **A label is there or it is not;** a change of labels takes 190 ms, or none for who
  asks for less motion.
- A line of a label is never wider than the builder counted.

**The renderer** draws the discs of each depth from the root, then the lines whose region has
that depth, then the lines between nodes, then the lit lines, the nodes with their rings, and
the labels.

- **Two buffers keep the ink exact.** One has the colour of the discs. The other has one number
  for each pixel, the strength of the line there. A stronger line replaces a weaker one, a disc
  over it lets a quarter through, and ink never adds up where lines cross.
- Picking draws the same lists in the same order, so what is picked is what is seen on top.
- Labels are a 2D canvas above, so the browser shapes the text.
- **A figure is written as an SVG from the lists of the scene,** in the colours of paper. The PNG is a
  picture of that SVG, with the fonts in it, so the two cannot differ.
- A frame is drawn only when the state, the data or the size changed. On a software renderer
  only a view that moves has less detail; a view at rest has everything.
- Nothing lives only on the graphics card: the renderer is made again when the browser took the
  context and gives it back.

**The state of the view** is one plain object, replaced and never changed in place. A preference
(theme, density) is not in it, and is never in the link of a view
([ADR 0039](0039-how-a-default-is-chosen.md)). A change says whether it is a step, which the
browser's Back undoes, or a move.

### 7. The seam for tools

A tool, a panel or a view beside the map is a function `(map, place) → stop`. It gets an element
to fill and a handle, and never the renderer. The handle has the state and a way to change it,
the source, what the last scene drew as data, the names of any region or node, and what is at a
point. A tool that needs something new on the map adds a field to the state, which the scene
reads. So the tools of #504 and #312 are one file each.

## Why

- **No dependency** keeps the page one file that opens from a disk and that nobody has to
  update. The code is 90 KB compressed.
- **The two buffers were tried in both browsers:** the ink at a crossing, under one disc and
  under two agreed with the arithmetic to 0.003 on SwiftShader, on llvmpipe and on a graphics
  card.
- **Without the cache of the browser,** the first view of three real maps was whole after 1.3 s
  and not 1.9 to 2.3 s, with 200 ms for each answer (exploratory).

Tried, and not taken:

- each tile drawn apart: a ring is cut where it leaves its tile;
- lines blended by opacity: ink adds up where they cross;
- labels that fade by the zoom: a view at rest between two zooms showed them half there;
- a limit on the nodes of a view at rest: roadNet-CA showed 553 of its 3,619 nodes in view, and
  groups lost their shape;
- Vite: a server and a system of plugins, for two files;
- labels drawn by WebGL: an atlas of letters, for time that nobody has measured.

## Consequences

- The rule of the lines and the scene are tested in Node, without a browser.
- The browsers of the tests take 614 MB on the disk, once for all worktrees.
- The nearest whole zoom needs up to twice as many tiles in each direction as the zoom below.

## What would change it

- Measurements show that the scene or the canvas of the labels is the longest part of a frame:
  then the lists are kept for each tile, or the labels become pictures on the graphics card.
- The ink in 8 bits shows steps on a dark canvas: then it takes 16.
