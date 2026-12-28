# Idea: what a plan, a warning and a refusal do not say yet

A case of disk whose words are not built. The rest is in `docs/ux-contract.md` § 3 to § 5. A
direction, not an obligation; the figures are invented. The number is the one that the issue
cites.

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
