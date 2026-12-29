# ADR 0007: one `.eg` file for each graph, and a map exported as PMTiles

- **Status:** accepted

## Context

A graph has edges, identifiers, columns and everything computed from them: in-lists,
communities, a map. They must travel together, open from any source of positional reads (a
file, a memory map, an HTTP range, a file in a browser), and survive a crash while a result is
added. A map must also be served as a static file.

## Decision

- **A graph is one `.eg` file,** in every state, also while it is built (ADR 0027).
  `docs/spec/eg-container.md` owns the format: a table of sections, each with its content hash
  and a value for each of its blocks.
- **What a run reads is checked at its first read,** block by block, in every section (ADR 0004).
- **What is computed is appended** as new sections with a new table. The bytes that an earlier
  commit can see are never written again. `compact` gives the space back.
- **A commit is safe beside a reader.** A reader maps only the range from byte 8192 to the
  committed end. A writer of the same process may then commit, and each write that would reach
  a mapped range is refused.
- **Formats inside a section have their own specification** and do not refer to the container.
- **A map is exported as a separate standard PMTiles v3 file.**

## Why

- **One file cannot lose a part,** and a user copies, shares and deletes it as any other file.
- **Opening costs two reads,** the header blocks and the table of contents, whatever the size.
- **A crash leaves the previous commit or the new one.** The tests stop a commit at every step,
  with lost, torn and reordered writes, and kill a writer with `SIGKILL`. They show the death of
  the process; the behaviour of a drive at a loss of power is argued in the specification (§ 8),
  not measured.
- **The specification is enough to read a file.** `tools/check_container_python.py` is a reader
  written from the text alone.
- **PMTiles needs no server.** Any static host with range requests can serve it.

## Consequences

- An operation that adds a result makes the file longer. The space of a replaced result stays
  until `compact`.
- On Windows no guard sees a write into a mapped range; Windows itself refuses only to make a
  mapped file shorter.

## What would change it

- A crash between two steps of a write leaves no valid table, or opening a large file takes more
  than two reads.
- `compact` is needed so often that a folder of files would be simpler for the user.
