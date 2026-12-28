# The design system of Everygraph

How everything of Everygraph looks and speaks: the viewer, the map, the terminal, a notebook,
an exported page, a figure, the site. It is kept for good, and it has one home, this folder.

## What is where

| Path | What it has |
|---|---|
| [`SPEC.md`](SPEC.md) | The rules and their reasons. Start here. |
| [`tokens.css`](tokens.css) | Every value: colour, size, space, radius, time. Two themes, the dark one under `data-theme="dark"`. The only source. |
| [`pages/`](pages/index.html) | The rules, drawn. Open `pages/index.html` from the disk: it needs no server and no network. |
| `fonts.css`, `fonts/` | Inter and JetBrains Mono, with their licences. |
| `icons.svg` | The icons, as one sprite: a grid of 16 units, a stroke of 1.5, `currentColor`. |
| `tokens.json`, `mark/` | Written from `tokens.css` by `tools/build.py`: the values for a program that cannot read CSS; the mark and the favicon as SVG. |
| `social/` | The card that a link to the repository shows: `card.html`, `render.mjs` and the picture. |
| `tools/` | Below. |

| Page | What it shows |
|---|---|
| [`foundations.html`](pages/foundations.html) | the name, the mark, type, colour, space, icons |
| [`components.html`](pages/components.html) | each control and panel, with all its states |
| [`data.html`](pages/data.html) | the palette, tables, and the map: outlines, colours, lines, names, states |
| [`terminal.html`](pages/terminal.html) | the command line |
| [`notebook.html`](pages/notebook.html) | the cards of Python objects |
| [`export.html`](pages/export.html) | figures, a shared page, an embed, a citation, file icons |
| [`web.html`](pages/web.html) | the site and the documentation |

A part that is designed and not used yet says so, with the issue that builds it. All data on
the pages is invented. Ideas for what is not designed yet are in
[`design/preview/`](../preview/README.md).

## How to use it

- Write `var(--name)`, never a colour. `tools/lint_colours.py` checks each stylesheet of the
  product.
- Show a data colour (`--d*`, `--s*`, `--v*`) for data only, and always with a label.
- The npm package is `@everygraph/style`; `package.json` says what it ships. It is private
  until the first release.

## How to change it or add to it

1. **The rule first:** its place in `SPEC.md`, with the reason in one sentence.
2. **A value** goes into `tokens.css` and nowhere else. Then run
   `python3 design/system/tools/build.py`, which writes `tokens.json`, `mark/` and the
   drawings of the pages, and `node design/system/tools/measure.mjs`, which measures the
   contrast and the palette and fails under a floor.
3. **A component or a state** gets its drawing on its page, in both themes, with the tokens
   and the parts of `pages/assets/`. It is "designed, not used yet" until the product has it.
4. **An icon** goes into `icons.svg`; then `build.py`.
5. **A palette** comes from `tools/search-palette.mjs`; then measure it.
6. A change that a person sees in the product has a page in [`preview/`](../preview/README.md) first.

| Tool | What it does |
|---|---|
| `build.py` | writes the generated files; `--check` fails when one is old |
| `measure.mjs` | contrast, the distance between data colours, the steps of the scales |
| `lint_colours.py` | finds a colour that is not a token in the stylesheets of the product |
| `widths.mjs` | the widths of the characters, which the map builder lays its names out with |
| `search-palette.mjs`, `color.mjs` | search for a palette; the mathematics of colour |

They need Python and Node, and no package. The pull requests run `build.py --check`,
`measure.mjs` and `lint_colours.py` (`.github/workflows/docs.yml`).

## Licences

What the package ships, the tools and the code of the pages: Apache-2.0 or MIT. The fonts: SIL
Open Font License 1.1. The text and the pictures of the documents: CC BY 4.0
([`LICENSE-DOCS`](../../LICENSE-DOCS)).
