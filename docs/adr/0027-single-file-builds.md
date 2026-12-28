# ADR 0027: a graph is one file at every moment, and a build keeps its parts in scratch space

- **Status:** accepted

## Context

[ADR 0007](0007-eg-container.md) makes a graph one `.eg` file. A build can take an hour, and a
map is built in several phases. Some engines use a directory of files while they build.

## Decision

- **Nothing about a graph is ever a directory.**
- **A new graph** is written as `NAME.eg.partial` and gets its name when it is safe on the
  drive. What the build needs to continue after a stop is in the scratch directory of the job,
  with a list of its parts (`docs/ux-contract.md` § 5).
- **A result is added to an existing file** by the same protocol of commits
  (`docs/spec/eg-container.md` § 8). A stop at any moment leaves the state before or the state
  after, and changes nothing that the file held.
- **One process writes a file at a time.**
- **`everygraph compact`** writes a new file without the space of the results that were
  replaced, and renames it over the old one. `everygraph info` says how much space that is.

## Why

- A browser gives one file, and a static server gives one file for each address. A directory
  would need an archive around it to travel, and then it is one file again with a second format.
- A directory would not make a build safer: what continues a build is the scratch directory, and
  the output receives only parts that are complete.
- A file opens with two reads whatever its size. The tests stop a writer at every step of an
  update, and kill one at random moments.
- Compaction is rare: a result under a new key leaves no space to get back.

## Consequences

- A file that opened at an older commit, because its newest table is damaged, is not written
  without the consent of the caller.
- The time of `compact` on a large file was not measured. It copies every live byte once.

## What would change it

- Results are replaced so often that users must run `compact` to keep their disks.
- Several processes must write one graph at once.
