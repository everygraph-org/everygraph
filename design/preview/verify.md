# Idea: what a damaged graph file says

A person copied a graph over a bad network, or keeps it on an old disk. What `verify`, `info`
and a run say to that person, when the bytes that a run reads are checked. A direction, not an
obligation; the figures are invented. Issue #1141.

**The rule of the words: "intact" is said only of a file whose every byte was read.**

## The three depths of `verify`

| Command | What it does | What it can say |
|---|---|---|
| `everygraph verify FILE` | reads every byte, and compares each part with the hash that was written with it | intact, or damaged |
| `everygraph verify FILE --deep` | the same, then checks that the parts agree with each other: every list, every number that was counted | intact, or damaged |
| `everygraph verify FILE --quick` | reads the header and the table of contents, as each command does when it opens a file | right, or damaged; never intact |

The usual one reads every byte, because who asks "is my copy good?" wants that answer. It takes
about as long as a copy of the file.

```text
✓ transfers.eg is intact.

  checked   every byte of its 14 sections; --deep also checks that they agree
  read      496 MB
  commit    generation 3
```

```text
✓ transfers.eg is intact.

  checked   every byte of its 14 sections, and that they agree
  read      496 MB
  commit    generation 3
```

```text
✓ The header and the table of contents of transfers.eg are right. Its data was not
  read.

  read      1.2 MB, with 11 of its 14 sections
  not read  495 MB; everygraph verify transfers.eg reads them
  commit    generation 3
```

A damaged file names each part that is damaged, on each depth in the same words:

```text
✗ transfers.eg is damaged: 1 problem.

  out.data: its bytes are not those that were written

  Ways forward:
    restore a copy of the file, or build it again from its input

Nothing was changed.
```

- The status is 0 for the first three and 5 for the last.
- `--quick` with `--deep` is a usage error: `Use --quick or --deep, not both.`
- Not `--deep` as the only one that reads every byte, as it is now: the word "intact" was then
  said of a file whose data nobody had read.
- Not "intact as far as it was read" for `--quick`: people read the word and not the rest.

### The same facts in `--json`

| Key | `verify` | `--deep` | `--quick` |
|---|---|---|---|
| `depth` | `"bytes"` | `"deep"` | `"quick"` |
| `intact` | `true` or `false` | `true` or `false` | `null`, or `false` for a problem that it found |
| `bytes_read`, `bytes_unread` | the bytes of the sections; 0 | the same | what was read; the rest |

`depth` takes the place of `deep`. `intact` is `null` where nobody knows.

## A run that meets a damaged block

Each block of a file is checked the first time that a run reads it. A block that is not what was
written ends the run: nothing is printed as a result, and nothing is kept in the file.

```text
✗ transfers.eg is damaged: the bytes of its section out.data are not those that
  were written.

  Ways forward:
    everygraph verify transfers.eg    what is damaged
    restore a copy                    of the file, or build it again from your
                                      data, with everygraph ingest

Nothing was changed.
```

In Python it is `CorruptFile`, with the same sentence. The status is 5 on the command line.

- The section has its name of the file, since `verify` and `info --json` name it so.
- Nothing is repaired: a hash says that a block is wrong and not what was in it.

## `info`

One line says how the file is protected, so that who keeps a graph knows what to expect:

```text
  file      generation 3 · 14 sections
  checked   each block of 64 KB, when a run first reads it
```
