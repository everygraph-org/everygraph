# Third-party material in this repository

Everything in this repository is the Everygraph contributors' work under the licences
named in [README.md](README.md#licence), except the files below, which keep their own
licence. Dependencies that Cargo downloads are not in the repository; their licences are
checked by `cargo deny check` against `deny.toml`. A wheel and a program to download carry them
(`LICENSES-CRATES.txt` and, for Rust's standard library, `LICENSES-RUST-LIBRARY.html`). A wheel for
musl Linux also holds a copy of `libgcc_s` of GCC, with its licence (`LICENSES-LIBGCC.txt`).

The fonts below are in one file of a crate too: the page that shows a map
(`crates/everygraph-host/src/serve/viewer.html`, and `viewer/dist/viewer.html`) has Inter and JetBrains
Mono in itself, with the texts of their licence. So the command and the wheel carry them too. No other
of these files ends up in a build of the engine.

## The licence of libgcc

`tools/libgcc/COPYING3` and `COPYING.RUNTIME`, from GCC 14.2: the GNU General Public License,
version 3, and the GCC Runtime Library Exception, version 3.1. Copyright 2007 and 2009 Free Software
Foundation, Inc.; anybody may copy them, and nobody may change them. No code of GCC is in this
repository: `tools/wheel_inputs.py` puts the two texts in the wheels that hold `libgcc_s`.

## Fonts of the design system

Shipped with the design system (`design/system/`) and used by the pages under `design/`, through
`design/system/fonts.css`. Unmodified.

| Files | Font | Copyright | Licence | Licence text |
|---|---|---|---|---|
| `design/system/fonts/InterVariable.woff2`, `InterVariable-Italic.woff2` | Inter | 2016 The Inter Project Authors (<https://github.com/rsms/inter>) | SIL Open Font License 1.1 (`OFL-1.1`) | `design/system/fonts/Inter-LICENSE.txt` |
| `design/system/fonts/JetBrainsMono-Regular.woff2`, `-Medium`, `-Bold`, `-Italic` | JetBrains Mono | 2020 The JetBrains Mono Project Authors (<https://github.com/JetBrains/JetBrainsMono>) | SIL Open Font License 1.1 (`OFL-1.1`) | `design/system/fonts/JetBrainsMono-OFL.txt` |

The OFL allows the fonts to be used, embedded and redistributed with other software,
provided that the licence text travels with them and the fonts are not sold on their
own. The licence files sit next to the fonts for that reason; keep them together.
