# Idea: what a plan, a warning and a refusal do not say yet

Three cases of memory and disk whose words are not built. The rest is in
`docs/ux-contract.md` § 3 to § 5. A direction, not an obligation; the figures are invented. The
numbers are those that the issues cite.

## R5. Free disk when scratch and output are on two drives

The `machine` line gives the free disk of the output's drive only, also when the scratch is on
another one. With two drives it gives two figures, each with its name, and the plan checks its
scratch and its result against their own drive. Issue #1027.

```text
  machine   16 cores · 61 GB RAM (40 GB free) · 1.4 TB free for scratch,
            220 GB free for the output
```

- Not a `disk` line of its own, always: with one drive, the usual case, it adds a line that says
  nothing new.

## U6. A run whose file does not fit beside it

A run whose graph file does not fit in the free memory beside it reads the file many times:
seconds become many minutes. The run is right and only slow, so a warning before the work says
what it costs, and the user decides. The running line says how much was read. Issue #1021.

```text
! g.eg does not fit in memory beside this run: it is read many times.

  The run holds 943 MB, the edges take 644 MB, and 130 MB are free for them.

  Faster:
    with 514 MB more free on the machine, or in the container's limit

  The run goes on. Ctrl-C stops it safely.
```

```text
  kcore     round 12 · 38 GB read, 59 times the edges
```

- **It names no budget.** The pages of the file are not in the budget: they take what the
  machine, or a container's limit, leaves beside the run. A larger `--memory` changes nothing.
- Only a run that reads the edges through a memory map of the file says it. The plan of a stream
  says already that it reads in passes.
- Where the number of passes is known, the second line ends with it: `…, and 130 MB are free for
  them: 12 passes read 7.7 GB.`
- The bytes are those that the process read from the disk, on Linux. Elsewhere the running line
  has the round alone.
- Not a higher least budget: a run that ends, slowly, would be refused.

## R8. A run that counts twice

Most operations know their memory before they start. Communities learn it in two steps. The run
counts its first quotient graph (the graph whose nodes are the communities) after about half of
its time, and the second one late: at 86 to 95 % of the run on Friendster. After the
first count one size is still open, and it is at most the first. Issue #1021.

At the first count the run refuses only when what it counted does not fit. The way that is
enough for certain comes first: who copies it comes to the end.

```text
✗ Not enough memory to go on.

  communities needs at least 31 GB, now its first quotient graph is counted. The
  size of the second is known only late in the run. The budget is 24 GB.

  Ways forward:
    --memory 51GB           enough, whatever the size of the second
    --memory 31GB           at least this; it may be refused again at the second

Nothing was changed.
```

When the count fits and the safe budget does not, the run goes on and says it at once, so that a
late refusal surprises nobody:

```text
! communities may need more than its budget, late in the run.

  It needs at least 31 GB, now its first quotient graph is counted, and at most
  51 GB, by the size of the second. The budget is 40 GB.

  To be sure:
    --memory 51GB           enough, whatever the size of the second

  The run goes on. Ctrl-C stops it safely.
```

A refusal at the second count has the words of `docs/ux-contract.md` § 3.5: `communities needs
41 GB, now counted exactly.` The plan says all this before the run:

```text
  fits     8.1 GB of 40.0 GB budget (--memory) to count the first quotient
           graph, then up to 104 GB: decided once it is counted, and again at
           the second
```

- When the safe budget is more than the machine has, the other way stands alone. The warning
  then has no way, and its second line ends with `more than this machine has`.
- In the document of the refusal `when` is `checkpoint`, `cause.named` is `first_count` and
  `smallest_budget_bytes` is `null`: no run knows it yet. The warning is an event with the code
  `memory-open`; in Python it is a warning with the same text.
- Not a refusal whenever the safe budget does not fit: it would stop most runs that come to
  their end.
