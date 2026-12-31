# Idea: what an ingest counts while it runs

The line of a running phase of `ingest` and of `eg.read`, for a text file of 40 GB with weights. The
figures are invented. The finished lines do not change. Issue #1022.

## Today

```text
  reading      ████████░░░░░░░░  52% · 96/s · about 50 s left             52 s
```

```text
  identifiers  ░░░░░░░░░░░░░░░░  141 M identifiers · 5.6 M/s              25 s
```

```text
  checking     ░░░░░░░░░░░░░░░░  4% · 1/s                                  2 s
```

- `reading` counts blocks of the file, and a block is a size of the program: `96/s` says nothing.
- `identifiers` counts what it has, and not how many there are.
- `checking` counts the sections of the graph file. One of them can be nine tenths of it, so the line
  stands at 4 % for most of the time.

## After

```text
  reading      ████████░░░░░░░░  52% · 410 MB/s · about 50 s left         52 s
```

```text
  identifiers  ██████████░░░░░░  66% · 5.6 M/s · about 13 s left          25 s
```

```text
  checking     ██████████░░░░░░  64% · 1.9 GB/s                            2 s
```

- `reading` and `checking` count bytes, which a person can compare with the speed of the disk.
- The number of the identifiers is known once they are all read: from there `identifiers` has a
  percentage. It is a few percent above the count at the end, so the line can end before 100 %.
- A compressed input has no percentage while its plain copy is written: how long the plain text will
  be is not in the file.
- With a table of nodes or with two types of node, `identifiers` counts without a percentage up to the
  last set. Integers that fit in a bitmap have no count: that phase is over in a moment.

In Python the bar and the events (`total`, `done`, `unit`) are the same.
