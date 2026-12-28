# The `.eg` container: byte layout, version 1.0

Status: specification, not frozen: no release freezes it, and only the owner's word does
(#273). Until then the code reads and writes the last state alone. Its version number
becomes 0.N, the number of the format, with #1023. Written by #28 (container spec); the graph identity, the column digests
and the stored form of results by #432 (eg identity and results).
Implemented by `crates/everygraph-format/src/container/` and `src/identity.rs`; an
independent reader written from this text alone is `tools/eg_container.py`. The decision it implements is DESIGN D7 with ADR 0007,
and ADR 0027 for single file against directory bundle.

A graph file holds named, content-hashed **sections**: the parts of the graph
(adjacency, identifier dictionary, columns) and everything derived from it later
(in-adjacency, results, hierarchy, layout, indexes). Nothing in a section refers to the
container: each section's own format is specified separately (`eg-adjacency.md`,
`eg-columns.md`, the dictionary's sections in `everygraph_ingest::ids`; results in
§ 6). The container only says where each section is, what it is, how to check it and
how it was made, and how sections are added without risk to what the file already
held.

Contents: 1 Conventions · 2 Header blocks · 3 Sections · 4 Table of contents ·
5 Kinds and codecs · 6 Provenance records · 7 Reading · 8 Updating · 9 Compaction ·
10 Versions · 11 Memory maps and concurrent use · 12 Decided here · 13 Segments
(reserved).

```
offset 0      header block 0   (4096 bytes; 128 used)
       4096   header block 1   (4096 bytes; 128 used)
       8192   section          at a multiple of 4096, then ≥ 16 zero bytes to a multiple of 4096
              section …
              table of contents (aligned and padded the same way): the last committed item
              … bytes left by a write that was never committed (none in a clean file)
```

---

## 1. Conventions

- All integers are little-endian. Offsets and lengths are `u64` and count bytes from
  the start of the file.
- Floating-point values are IEEE 754 binary32 or binary64, little-endian. Result and
  derived sections store NaN only as the canonical quiet NaN (`0x7FC00000`,
  `0x7FF8000000000000`) and never −0.0, which is written as +0.0: the same result is
  then the same bytes, and the same hash, on every platform
  (`docs/research/sota-numerics.md`). This is a rule for the writers of those sections;
  the container does not inspect them.
- **BLAKE3** is the BLAKE3 hash function (O'Connor, Aumasson, Neves, Wilcox-O'Hearn,
  2020) in its default mode (not keyed, not derive-key), with the standard 32-byte
  output.
- An **item** is a section or a table of contents. The **padded end** of an item of
  length `len` at `offset` is `ceil((offset + len + 16) / 4096) × 4096`: the first
  multiple of 4096 at least 16 bytes after its last byte.
- "Reserved" fields are written as zero by writers of this version and **ignored** by
  readers, so that a later minor version may use them for information an older reader
  can do without (§ 10).

## 2. Header blocks

The file starts with two **header blocks**, block 0 at offset 0 and block 1 at offset
4096, each 4096 bytes. Each block is a complete header on its own. A commit writes one
of them; the other holds the commit before (§ 8). Bytes 128 to 4095 of each block are
zero and are not read.

```
offset  size  field
0       8     magic              89 45 47 52 41 50 48 0A  ("\x89EGRAPH\n")
8       4     byte order         0x0A0B0C0D (bytes 0D 0C 0B 0A)
12      2     major version      1
14      2     minor version      0
16      4     block              0 or 1: which block this is; must match its position
20      4     reserved
24      8     generation         1 … 2^64 − 1: the number of the commit this block records
32      8     required features  bit set (§ 10); bit 0 reserved (`segments`)
40      8     optional features  bit set (§ 10); none defined in 1.0
48      8     TOC offset         where the table of contents starts
56      8     TOC length         its length in bytes
64      32    TOC hash           BLAKE3 of the TOC's TOC-length bytes
96      32    block hash         BLAKE3 of bytes 0 … 95 of this block
```

A block **counts** only when its magic is right and its block hash matches; a reader
reads the version only from a block that counts. A block with the magic whose hash does
not match is **torn**, whatever bytes 8 to 95 hold. A commit cut short writes a prefix
of the new block over whatever the block held before, and after a power cut that may be
garbage: the new magic and byte order can then stand beside a major version that is
garbage, and that block must read as unfinished, not as a file of another version.
Bytes 0 to 15 (magic, byte order, versions) and the block hash (bytes 96 to 127, BLAKE3
of bytes 0 to 95) keep their place and meaning in every version, so that a reader can
always tell a foreign block from a torn one.

A block that counts is:

- **foreign** — a file this reader does not read (§ 7) — when its byte order is written
  big-endian (bytes `0A 0B 0C 0D`), or when its byte order is `0x0A0B0C0D` and its major
  version is above 1;
- **valid** when its byte order is `0x0A0B0C0D`, its major version is 1, its generation
  is not 0 and its block field is its position (0 at offset 0, 1 at offset 4096; a block
  copied to the other place is not valid);
- otherwise not valid, and treated as torn: no writer writes such a block.

The magic's first byte is not ASCII (it catches transfers that drop the eighth bit) and
its last is a line feed (it catches line-ending conversion), as in PNG.

## 3. Sections

A section is a run of `length` bytes at `offset`, where `offset` is a multiple of 4096
and at least 8192, followed by zero bytes up to its padded end (§ 1). Sections may have
length 0. No item starts before the padded end of another: sections and their padding
never overlap, and every section ends, padding included, at or before the offset of the
table of contents that lists it.

Two things follow. A SIMD decoder may read up to 16 bytes past the end of any section
and see zeros, inside the file. And every section starts on a 4 KiB boundary, so that
direct I/O and memory maps can address it without copying.

The container never needs a section in memory as a whole: hashes are computed in
pieces, sections are read through positional reads. Whether *using* a section needs one
large allocation is up to the section's own format; the rule of the project (no single
allocation above 2 GiB, for wasm32) applies there.

## 4. Table of contents

The table of contents (TOC) lists the sections of one commit. It is stored at a multiple
of 4096 and padded like a section; its length is exactly `32 + n × entry size + names
length`.

```
offset  size  field
0       8     magic          "EGTOC\0\0\0"
8       4     entries        n
12      4     entry size     72 in 1.0; a multiple of 8, at least 72
16      8     names length   bytes of the name area
24      8     reserved
32            n entries of entry-size bytes each, sorted by name
              the name area: names-length bytes
```

An entry (the first 72 bytes; a later minor version may make entries longer, and a
reader skips the bytes it does not know):

```
offset  size  field
0       4     kind         what the section holds (§ 5); never 0
4       2     codec        how its bytes are encoded (§ 5)
6       2     reserved
8       8     offset       a multiple of 4096, at least 8192
16      8     length
24      32    hash         BLAKE3 of the section's length bytes (padding not included)
56      4     name offset  into the name area: the sum of the name lengths of the
                           entries before this one
60      4     name length  1 to 1024
64      4     provenance   the index (0-based, in this TOC) of the entry holding the
                           provenance record of this section, or 0xFFFFFFFF for none
68      4     reserved
```

- A **name** is 1 to 1024 bytes of UTF-8, unique in the TOC. Entries are sorted by name,
  bytewise and strictly increasing, which also proves the names unique. Names are not
  interpreted by the container; the graph layer gives them meaning
  (`adjacency.out.index`, `ids.keys`, `results/…`).
- Names beginning with `seg/` are reserved for segments (§ 13): `seg/` + the segment
  number as 8 lowercase hexadecimal digits + `/` + the name the section would have in an
  unsegmented file (`seg/0000002a/adjacency.out.index`). The base run keeps the names
  of an unsegmented file. Bytewise name order then groups a segment's sections and
  orders segments by number. Such names go with required bit 0, as kind 6 does (§ 10):
  a file with segments sets the bit and a 1.0 reader refuses it first, and a TOC that
  holds a `seg/` name in a file *without* the bit breaks a rule (§ 7). So no 1.0 reader,
  writer or compaction ever meets one in a file it accepts. A 1.0 writer writes no such
  name (nor kind 6).
- The **name area** is exactly the names, concatenated in entry order: entry `i`'s name
  offset is the sum of the lengths of the names before it, and the names length is the
  sum of all of them. A reader checks both. So what a reader holds of the names is at
  most the size of the TOC: names cannot overlap or be read twice.
- A provenance reference names another entry of the same TOC, whose kind is 1
  (provenance record). An entry of kind 1 has no provenance reference (0xFFFFFFFF):
  records do not refer to records, so a copy of the file can always put every record
  before the entries that refer to it. An index is valid only within its TOC: a writer
  that rewrites the TOC renumbers it.

## 5. Kinds and codecs

The **kind** says what a section's bytes are; it is assigned by the specification that
defines them. A reader that does not know a kind lists the section, can verify and copy
it, and otherwise ignores it: that is how later issues add artifacts without a new
version. A section that a reader *must* understand to read the file correctly is
announced with a required feature (§ 10), not by its kind.

Kinds 2–5 define the graph and are not optional for a reader that reads the graph;
"unknown kinds are skipped" applies only to kinds a reader does not know, and a section
added after 1.0 that a reader must understand is announced with a required feature.
(Within the adjacency format, whether an adjacency has `.events` is announced by its
index's own flags, `eg-adjacency.md`; the container needs no bit for it.)
Kinds 7–9 hold property columns (`eg-columns.md`): a reader that reads a column reads
its sections of all three kinds, and one that uses no column may leave them unread.

| Kind | Meaning | Specified in |
|---|---|---|
| 0 | not allowed | — |
| 1 | provenance record | § 6 |
| 2 | compressed adjacency, index | `eg-adjacency.md` § 3 |
| 3 | compressed adjacency, data | `eg-adjacency.md` § 1 |
| 4 | one section of an identifier dictionary (the name, `ids.*`, says which) | `everygraph_ingest::ids` (#34) |
| 5 | event offsets of an adjacency (`<name>.events`): where each pair's events start, for graphs that keep repeated pairs as events | `eg-adjacency.md` |
| 6 | segment manifest (`segments`, one per file); reserved, not written by 1.0 | § 13 |
| 7 | a property column, or a column of a result: a complete Arrow IPC file (`<scope>/arrow/<column>`, `<result>/arrow/<column>`) | `eg-columns.md` § 3, § 6 here |
| 8 | the layout of a property column (`<scope>/layout/<column>`) | `eg-columns.md` § 4 |
| 9 | the statistics of a numeric property column (`<scope>/stats/<column>`) | `eg-columns.md` § 5 |
| 10 | typed values (EGRES): the section and the typed parts of a result with parts; without parts, a result in the form before its stored form, which a reader lists and never serves | § 6 |
| 11, 12, 13 | an adjacency that is part of a result: its index, data and events, laid out as kinds 2, 3 and 5; it is not the graph's | § 6, `eg-adjacency.md` |
| 14 | the statistics of an adjacency (`<name>.stats`): counts of its lists that a planner reads without a pass over them; optional | `eg-adjacency.md` § 3.3 |
| 15 … 0x7FFFFFFF | assigned by later specifications (layout, indexes) | — |
| 0x80000000 … 0xFFFFFFFF | private and experimental use; never assigned | — |

The **codec** says how the stored bytes encode the content. Version 1.0 defines only 0:
the stored bytes are the content. The hash covers the stored bytes, so a section with a
codec the reader does not know can still be listed, verified and copied, but not read.

## 6. Provenance records

A provenance record (kind 1, codec 0) says how the sections that refer to it were made:
the inputs, the parameters, the engine, the times. One record may serve many sections
(the fourteen sections of a dictionary and the two of an adjacency, written by one
ingest). A string is a `u32` length followed by that many bytes of UTF-8; a time is an
`i64` count of nanoseconds since 1970-01-01T00:00:00 UTC, with `i64::MIN` meaning "not
known".

```
offset  size  field
0       8     magic        "EGPROV\0\0"
8       4     version      1
12      4     reserved
16      8     started      time
24      8     finished     time
32            engine       string, such as "everygraph 0.1.0"
              operation    string, such as "ingest" or "pagerank"
              inputs       u32 count, then for each:
                             name       string (a path as given, a URL, a label)
                             bytes      u64
                             modified   time
                             algorithm  string: what the digest is ("blake3", or
                                        "blake3-first-last-1MiB" for the sample of
                                        ux-contract R-6); empty for none
                             digest     u32 length, then that many bytes
              parameters   u32 count, then for each: key string, value string;
                           keys unique and in increasing byte order
```

The record ends exactly at the section's end. A reader refuses a record longer than
16 MiB before reading it. The values are text chosen by the operation that wrote them;
`docs/api-sketch.md` § 2.8 lists what a result's record must hold to serve as its cache
key.

**Graph identity.** The **graph identity** names the logical graph a file holds: its
node count, whether it is directed, and the lists of its out-adjacency (`adjacency.out`)
with the multiplicity of each pair, which is the number of rows of the input that the pair
holds (`graph-semantics.md` § 2.4). It does not depend on how the lists are encoded: a
codec change, a re-encoding of long lists and `compact` keep it. The in-adjacency (a
function of the out-adjacency, `eg-adjacency.md` § 3.2), the identifier dictionary, the
property columns (each has a digest of its own, below) but the counts of a summed graph,
results and every other section do not enter it. So adding the in-adjacency or a column
keeps every stored result.

**The multiplicity.** A graph is **summed** when the parameter `duplicates` of its record
is `sum`. The multiplicity of a pair is then its value in the column
`adjacency.out.pair/arrow/edges`: a `uint64` of at least 1 for each pair, without nulls. A
summed graph has no `.events` section. In any other graph the multiplicity is the number
of events of the pair, 1 without a `.events` section, and a column named `edges` is a
column of the user, outside the identity. So the same rows have one identity whether they
are kept as events or summed: the analytic graph is the same (`graph-semantics.md` § 2.4).
What counts or reads the stored edges one by one (`num_edges`, a window) is not a function
of the identity, and a result that depends on it says so in its key.

The build computes it after the id mapping and writes it into the provenance record of
`adjacency.out.index` as the parameter `graph`, 64 lowercase hexadecimal digits, with the
parameter `graph.sections`: BLAKE3 of the 32-byte hashes of `adjacency.out.index`,
`adjacency.out.data` and the section that holds the multiplicities
(`adjacency.out.pair/arrow/edges` in a summed graph, `adjacency.out.events` when the file
holds it in any other), in this order, as 64 lowercase hexadecimal digits. A reader takes
the identity from the record, and only while `graph.sections` matches the hashes of those
sections in the table of contents: a record does not vouch for bytes written after it. It
never computes the identity; `everygraph verify --deep` computes it from the lists and
compares. A file whose `adjacency.out.index` refers to no record, or to one without a
well-formed `graph`, or whose `graph.sections` does not match, records no identity: no
result is served from it or stored in it, and it must be built again. So is a summed graph
without its column `edges`, which `everygraph verify --deep` finds damaged, and one whose
`graph.sections` covers the index and the data alone: its identity leaves the
multiplicities out. In this last one `everygraph verify --deep` finds no damage; it says
that the identity was not checked, and that the file must be built again (exit status 0,
`docs/ux-contract.md` § 6.4). A file without
`adjacency.out.index` holds no graph; its identity is that of the graph of no node,
undirected.

With `n` nodes, `P` pairs (the entries of the out-adjacency), `E` rows (the sum of the
multiplicities), `e(v)` the number of entries before the list of `v`
(`eg-adjacency.md` § 3), and `directed` the parameter `directed` (`true` or `false`) of
the same record, which `verify` also reads:

```
groups    the nodes, cut into runs of consecutive nodes: node v starts a group when v is
          a multiple of 65,536 (0 included), or when ⌊e(v) / 65,536⌋ ≠ ⌊e(v − 1) / 65,536⌋
leaf(g)   BLAKE3, over the nodes v of group g in order, of
            the number of entries of v's list  u64
            then, for each neighbour t of v in increasing order:
              t                              u32
              the multiplicity of (v, t)     u64, only when E > P
identity  BLAKE3 of
            "EGGRAPH\0"                       8 bytes
            n                                u64
            directed                         u8: 1 directed, 0 undirected
            P, then E                        u64 each
            leaf(0), …, leaf(G − 1)          32 bytes each, for the G groups in order
```

A graph of no node has no group. Neighbours are `u32` while `n` ≤ 2^32, and `u64` from
there on, so that the 64-bit ids of ADR 0003 need no new rule; a graph of this version
has fewer than 2^32 nodes. A group
holds at most 65,536 nodes, and at most about 65,536 entries but for one long list. Its
bounds are a function of the degrees alone: the build and `verify` hash groups in
parallel, and no choice of the encoding (the form of a list, records cut into chunks) moves them.

**Column digests.** Each property column (`eg-columns.md`) has a **digest** of its values.
The build computes it with the graph identity and writes it into the record of the
column's section of kind 7, as the parameter `digest.<section name>` (for example
`digest.adjacency.out.pair/arrow/weight`): the digest, then a space, then the 32-byte hash
of the column section it was computed from, each as 64 lowercase hexadecimal digits. A
reader takes the digest only while that hash is the section's hash in the table of
contents; a column written again has no digest until a new record gives one. The columns of
the in-adjacency (`adjacency.in.*`, the values of the out-adjacency's columns in another
order) and the columns of results have none. For a column of `r` rows whose type has the
layout code `c` and parameters `p1` and `p2` (`eg-columns.md` § 2, § 4; `p1` written as 0
for a dictionary-encoded column, whose code width is a choice of the encoding):

```
values    BLAKE3, over the rows in order, of each row's value:
            a type of fixed width   its stored bytes, little-endian (zeros for a null row)
            bool                    one byte, 0 or 1 (0 for a null row)
            text                    its length in bytes as u32, then its UTF-8 bytes
                                    (length 0 for a null row)
nulls     BLAKE3 of the row number of each null row, u64, in increasing order
digest    BLAKE3 of "EGCOLUMN" ‖ c (u8) ‖ p1 (u32) ‖ p2 (u32) ‖ r (u64) ‖ values ‖ nulls
```

So batches of another size, or the strings of a dictionary in another order, give the
same digest; a changed value, a null, another type or one more row give another.
`everygraph verify --deep` computes every digest from the values and compares.

**Lineage.** A result's record lists in its `inputs` what it read besides the graph's
lists (rule R8 of `docs/research/review-2026-12/r9-dynamic/synthesis.md` § 3):

- a property column: `name` its column section (`<scope>/arrow/<column>`; for a column of
  the in-adjacency, the same column of the out-adjacency), `bytes` 0, `modified` not
  known, `algorithm` `"eg-column"`, `digest` the column's 32-byte digest in the file that
  the operation read, which another may have replaced by the time the result is stored: a
  writer does not add a result to a file whose column has another digest;
- a section of the file, a stored result above all, in the order the operation read them
  (a layout reads a hierarchy, a hierarchy a community partition): `name` the section it
  read, `bytes` its length, `modified` not known, `algorithm` `"eg-section"`, `digest`
  its 32-byte section hash.

A result is **stale** when the file no longer holds one of its inputs as it was: a column
whose digest changed, is gone, or no longer has a digest of its bytes (its record cannot
be read, or holds no digest of these bytes); a section whose hash changed or that is
gone, or a result whose record cannot be read. A result in its stored form is read
through its columns: a result computed from one names each column section it read. **The check is recursive:** a reader also checks the inputs
of the result of every section it names (a section whose record is a result's record,
`results/…/<key>.provenance`, whatever its kind: a column, its layout or statistics, a
part), and of theirs, each record read once. A record need
not list what the results it read read, and one written by another program cannot hide a
change below it: a result computed from a result that read a column is stale as soon as
that column changes. An input of another `algorithm` (a file a build read, `"blake3"`
over that file) is the record's fingerprint of what lies outside the file and is not
checked here. A stale result is never served, and a listing names the inputs that
changed. A writer refuses to store a result whose inputs are not those the file holds.
So a changed column leaves every result that did not read it served, and a reader
checks a result without computing anything again.

**The identity of a segmented file is a chain over its batches** (§ 13; ADR 0028, S6).
`id_0` is the identity of the base run's graph, computed as above, and recorded in the
manifest when the first segment is appended. After the append of batch `k`, the identity
is `id_k = BLAKE3(id_{k−1} ‖ digest_k)`, the two values as 32 bytes each, where `digest_k`
is the **batch digest**: the identity, by the rule above, of the lists that batch `k`'s
run holds, as the append first wrote them, with `n` the node count `n_k` after the batch
and the directedness of the file. That is the rule for a batch that only adds events. The
digest of a batch that retracts events, which no version writes yet, covers apart the
events it adds and the events it retracts, each of these by its edge id, under a tag of
its own in place of `"EGGRAPH\0"`. So two batches have two digests when one adds what the
other retracts, and when they retract different events of one pair. Its bytes are given
with the issue that builds it (#111), and with them the digest of a column whose values
are in several runs. The manifest records each batch digest at the append; it is never
recomputed. A merge or a compaction writes new runs but keeps the manifest's batch
digests, so it never changes the identity: a file whose runs were all merged keeps its
manifest, required bit 0 and `id_k`. `verify` checks a merged run byte for byte against
the runs it replaced (ADR 0028, A3); that check, not the identity, protects stored results
against a faulty merge. A result keyed by `id_j`, with `j < k`, is a result about a prefix
of the current graph.

A reader serves a stored result only for a graph with the identity in its key, and only
while its inputs are unchanged: after an append the graph has a new identity, and results
stored before it remain what they are, results as of the earlier graph, never served as
results of the new one.

**Ids are never reused** (ADR 0003). A node or edge id names the same node or edge for
the life of the file, through appends, merges and compaction; a node whose events were
all retracted keeps its id. Every stored result is indexed by these ids.

**Results.** A result on the whole graph (`docs/api-sketch.md` § 2.8) is found by its own
provenance record, named `<result>.provenance`, where `<result>` is
`results/<operation>/<key>`. The record's operation is the operation (such as
`pagerank`), and its parameters are the result's **cache key** and the **facts of its
run**. The key: `graph` (the identity above), `version` (the version of the operation's
algorithm, in decimal, which each operation has in its registry entry; not the engine's
version, which is the record's `engine`), `deterministic` (`true` or `false`), every
parameter of the call that can change the result (`seed` and `precision` included; never
the memory budget, the thread count or the scratch directory), and the descriptor of its
columns (below). The facts are the parameters whose names begin with `run.`, which no key
parameter takes (below). `<key>` is 32 lowercase hexadecimal digits: the first 16 bytes of
BLAKE3 of the record encoded as above with only its operation and key set (engine empty,
times unknown, no inputs, no fact). A reader looks a result up by that name and serves it
only when the record's operation and parameters, its facts aside, are exactly the key it
asks for, the file's identity is the key's `graph`, and the result is not stale; the name
alone is never trusted. A look-up reads the record (checked against
its hash), the records of the columns it read, and the first bytes of the result's
sections, not the values: like any section, a result is checked against its hash when it
is verified (§ 7, § 12), not on every read. Storing a result under a key already stored
removes its old sections and record in the same commit. An operation name is not empty
and holds no `/`.

**The stored form of a result.** A result is a set of named, typed columns over a domain
(ADR 0033). Each column is stored as a property column (`eg-columns.md` § 3 to § 5), in the
sections `<result>/arrow/<column>`, `<result>/layout/<column>` and
`<result>/stats/<column>` (kinds 7, 8 and 9), each referring to the result's record. Their
bytes, types, nulls, statistics and checks are those of `eg-columns.md`: one reader serves
property columns and results, and pyarrow and Polars read a result as they read a column.
But the layout section of a column of a result is at most 64 KiB, about 1,600 batches (2^32
rows of 8 bytes are 64 of the default size), where that of a property column may be 16 MiB:
a reader refuses a longer one before it reads it, so a result is opened with a small fixed
amount of memory for each column.
No other section is named `<result>/…`, and no section is named `<result>`. Every column
of a result has the same number of rows: one per node of the graph, in graph order, for
the domain `nodes`; one for the domain `one`. A column of node ids holds no id at or past
the graph's node count (its statistics say so). The order of the columns is the
operation's (its registry entry): the key does not fix it.

A reader knows the domains, the roles and the parameters under `schema.` below. A record
whose descriptor holds another one is of a later version: a reader lists it and never
serves it, and `verify` leaves it unchecked; it is not damage. A result whose key a
reader asks for, and whose columns are not of the types the operation's schema gives (a
column of node ids aside, `uint32` or `uint64`), is damaged. A result whose record cannot
be read is listed as damaged, and the other results are listed still. `everygraph verify
--deep` decodes every provenance record once.

- **The column descriptor** is the Arrow field of each column (name, type, nullable) and,
  in the record's parameters, `schema.domain` — `nodes`, `pairs`, `levels`, `rows` (the
  node-keyed rows and groups of ADR 0033) or `one` — and for each column
  `schema.column.<name>`: `node` (a node id of the graph), `group` (the group key of a
  row) or `value`. They are part of the key: the schema is a function of the operation
  and its parameters (ADR 0032), so they add nothing that the call does not fix.
- **Node ids** are `uint32` while the graph has fewer than 2^32 nodes and `uint64`
  otherwise; every reader of version 1 accepts both for a column of node ids, and returns
  them to the user as u64-capable ids (ADR 0003, ADR 0033).
- **The null rule.** A row of a dense domain (`nodes`, `pairs`, `levels`, `one`) holds a
  value in every column, unless the column's field is nullable: a null then means that
  the row has no value (a node that a traversal did not reach), never a sentinel. A row
  of `rows` holds its `node` and `group` columns, never null, and a null in a `value`
  column for which it has no value. A node absent from a `rows` result has no row. A
  `rows` result has at least one column of node ids; every result has at least one
  column.
- Floating-point values follow § 1: canonical NaN, no −0.0.
- **The facts of its run** are parameters of its record under `run.`, values written as
  the other parameters are (counts in decimal, reals as Rust's `{}`, `true` or `false`).
  They never enter the key, and a look-up ignores them: a record with facts is found by
  the same key as one without. A writer refuses a key parameter under `run.` or `schema.`.
  The facts its operation's entry declares are under their names (`run.iterations`,
  `run.converged`, `run.components`); the executor's are under names that no entry's fact
  takes: `run.regime` (`in_memory`, `mapped`, `streamed`), `run.read_mode`,
  `run.resident_share`, `run.threads`, `run.reserved.<purpose>` (the peak bytes of each
  purpose of its budget), `run.memory.estimate` and `run.memory.peak` (the plan's estimate
  and the budget's peak, from which the relative error of `docs/ux-contract.md` P-9 is
  computed), `run.memory.untracked` (the most bytes the process's allocator held beyond
  the ledger), `run.passes.counted` and `run.passes.made`, `run.bytes_read`, `run.read_ns`
  (the wall time during which a read of the stream was under way), `run.fixed_ns` (from
  the start of the call to its first phase), `run.adaptation.<n>.pass`, `.what` and `.why`
  (the `n`-th change at a pass boundary, from 0), `run.wall_ns` and `run.cpu_ns` (the
  processor time of the threads of the call's pool from the first phase on). A fact that
  was not measured is absent, never 0: a `run.cpu_ns` of 0 was measured, below the clock's
  resolution. No fact holds a predicted time. A reader that does not know a fact ignores
  it.

**Typed values (kind 10).** A section of kind 10 holds the section of a result with parts
and its typed parts (below), whose specification (`eg-communities.md`) keeps this form
until #1059 decides it. A section of kind 10 named
`<result>`, with no part, is a result in the form written before the stored form: its key
has no descriptor, so no key a reader of this version asks for names it. Such a result
is listed (`everygraph info` shows it as of another version, stale) and never served;
`verify` checks it as any section, and running its operation again stores the result in
its stored form under another name. A writer of this version writes no such section.
A section of kind 10 holds:

```
offset  size  field
0       8     magic        "EGRES\0\0\0"
8       4     value type   1 u32, 2 u64, 3 f32, 4 f64
12      4     reserved (§ 1)
16            the values, little-endian; (length − 16) is a whole number of values
```

The values start 16 bytes into a section that starts at a multiple of 4096, so a memory
map serves them aligned for their type.

**Parts of a result.** A result that needs more than one array (the levels of a
community hierarchy, `eg-communities.md`) keeps the others as **parts**: sections named
`<result>/<part>`, where `<part>` is not empty, each referring to the result's own record.
A part holds typed values (kind 10, with the layout above) or an adjacency (kinds 11, 12
and 13, named `<part>.index`, `<part>.data` and `<part>.events`, with the layouts of kinds
2, 3 and 5; the events give each entry's weight). A reader finds a part only through its
result, and serves it only when it refers to the result's record. Storing a result under
a key already stored removes the old parts too, in the same commit. A part is not itself
a result: a listing of results counts its bytes with its result's. The adjacency of a
part is not the graph's: `verify --deep` checks its structure as for kinds 2, 3 and 5, and
that its lists are symmetric, loops allowed.

**Other parameters.** No field beyond the key/value parameters is needed for what the
measurement review asks a build to record (`docs/research/sota-measurement.md`, § 4,
challenge 7). These keys are conventional, so that every operation writes them the same
way: `order` (the vertex-ordering method: `input`, `first-appearance`, `sorted-key`,
`degree`, `seeded-relabel`), `order_seed` (its seed, when it has one), `directed`
(`true` or `false`) and `self_loops` (`drop` or `keep`) on the record of an adjacency's
sections, which `everygraph verify --deep` checks the lists against (symmetric lists,
no loop), `id_min` and
`id_max` (the range of the original identifiers, when they are integers),
`isolated_kept` and `isolated_dropped` (nodes with no edge kept in the graph, and
dropped by the build). The content hash of the source file is an input's fingerprint
(`algorithm` = `blake3`, `digest`), not a parameter. From the numerics review
(`docs/research/sota-numerics.md`, challenge 8): `seed` (the seed of a randomized
operation), `numerics` (the version of the engine's rules for bit-identical floating
point), `libm` (the version of the pinned maths library, rule R14), `weight_scale` (the
exponent of a fixed-point weight). Counts and seeds are
written in decimal; floating-point values as the shortest decimal that reads back to
the same bits (Rust's `{}`), never with a fixed number of digits. A set of nodes in a
result's key (`personalize` of PageRank) is written as its count, the word `nodes`, and
the first 16 bytes of the BLAKE3 hash of its node numbers in order, each 4 bytes
little-endian, in lowercase hexadecimal (32 digits). Two sets of one count have two keys.
The parameter `weight` is `edges`, or for a column of the edges the word `column`, a space
and the column's name, so that a column named `edges` has a key of its own; it is left out
when each pair weighs 1. A result that depends on a column of the pairs (the one that
`weight` names, or with `edges` the column `edges` of a graph read with `duplicates="sum"`)
names the column's section in the out-adjacency as an input. A reader does not serve a
result that depends on such a column and does not name it: a build that did not read the
column made it.

## 7. Reading

Opening a file costs **two positional reads**, whatever its size:

1. Read the first 4,224 bytes (block 0 and the used part of block 1; fewer if the file
   is shorter, and a block cut short by the end of the file is absent). Classify each
   block: *valid*, *foreign* or *torn* (§ 2), or *absent* (no magic). If the source
   fails this read, read the 128 bytes of each block on their own, so that one
   unreadable sector does not hide the other block; a block that still cannot be read
   is *unreadable*.
2. If either block is foreign, refuse the file, even when the other block is valid: a
   foreign block cannot come from a tear (its hash matches, § 2), it may hold the newest
   commit, and a reader that opened the other block would let a writer destroy it. A
   torn block never refuses the file, whatever version its bytes name: with one valid
   block, the reader opens that block's commit.
3. Take the valid block with the highest generation; on a tie, block 0. Refuse the file
   if *that block's* required features contain a bit the reader does not know (the
   other block's bits do not matter unless it is used). Read its TOC (TOC offset, TOC
   length), check the TOC hash, then check the TOC (below).

**Falling back.** If the TOC of the newest valid block cannot be used — its hash does not
match, it breaks a rule below, it lies outside the file, or the source fails to read it
— and the other block is valid, a reader opens that older commit instead and says that
it did. The update protocol never produces such a file; a disk that acknowledged a sync
it had not performed, a bad sector, or a failing network can. A read error is treated
like damage here because a reader cannot tell a bad sector from a passing failure; a
caller that would rather retry than see the older commit checks what the reader said.
If one block was unreadable and the other is used, the reader says so too: the
unreadable block may have held a newer commit. A reader says it fell back whenever the
block it used is not the first in the order of step 3 — on a tie whose block 0 is
unusable as well — so that a writer needs consent before overwriting the other (§ 8).

If no block is valid (and none is foreign), the file is refused: with the read error
when a block was unreadable; as "never completed" when a block has the magic (a first
commit that did not finish); as "not an `.eg` file" otherwise.

A reader checks, before trusting a TOC: the magic; the entry size; the exact length;
for every entry, kind ≠ 0, name length 1–1024, name offset equal to the sum of the
name lengths before it, valid UTF-8, offset a multiple of 4096 and at least 8192,
padded end at or before the TOC offset, no provenance reference on an entry of kind 1;
the names length equal to the sum of all name lengths; names strictly increasing; no two
sections overlapping (padding included); every provenance index naming another entry of
kind 1; and, in a file without required bit 0, no entry of kind 6 and no name beginning
with `seg/`. The TOC offset must be a multiple of 4096, at least 8192, and its length at
least 32 and at most 16 MiB.

**Length and padding.** A valid file is at least as long as its committed end (the TOC's
padded end, § 8), and every padding byte, after sections and after the TOC, is zero.
Opening checks neither (it reads only the header and the TOC); verification checks
both. Verification also checks bytes 128 to 4095 of both header blocks. The other
block — not the one the file reads from — holds a valid header or is empty, unless a
commit was cut short while it was being written: such a block, which no reader can
tell from a damaged one, is reported as a note, not as damage. When the file reads as
an older commit than one it holds — the newest table of contents is unusable, or the
newest header block is not valid while the table it points to is whole and lies past the
committed end (§ 8) of the older one — verification names the lost generation, the one
after that of the older commit; that too is not damage of what the file reads as.

A section is checked against its hash when it is used for something that must be right
(`everygraph verify`, compaction, a provenance record) — not when the file is opened,
which would read the whole file.

**No amplification.** No field of a header block or of the TOC may make a reader
allocate or read more than a bound linear in the bytes the field refers to, and every
bound is checked before the allocation or the read: the header read is fixed (4,224
bytes); the TOC is read only once a valid header points to it and is at most 16 MiB;
entries and names are counted against the TOC's own length (§ 4), so what a reader
holds after opening is linear in the TOC; a provenance record is at most 16 MiB and at
most its section; sections are hashed and copied in bounded pieces, never read whole
for the container's sake; and no pointer is followed from a section to another section,
so nothing is read twice or recursively. A later minor version that adds a pointer
states its bound in the same terms.

## 8. Updating

Sections are added to a file, never changed in place. A writer works on one file at a
time, with no other writer on it (§ 11), and its storage offers positional writes, a
length, and a **sync** after which everything written before it survives a crash of the
machine (in Rust, `everygraph_core::ByteSink`; on a native file, `fsync`).

**Appending.** The **committed end** of a file is the padded end of the TOC of its
newest valid commit. Sections are written from the committed end on, one after
another, each followed by explicit zero padding (the bytes there may be left over from
an earlier write that was never committed, so they are written, not assumed). Nothing
before the committed end is written, except the header block of step 3 below.

**Committing** makes the new set of sections the file's state. With `g` the generation
of the newest valid header block (0 for a new file) and `B` the *other* block (block 0
for a new file):

1. Write the new TOC — every section of the commit, those carried over from the
   previous TOC included — at the next multiple of 4096 after the last section, with
   its zero padding; set the file's length to the TOC's padded end (which also cuts
   off any older uncommitted bytes past it).
2. **Sync.**
3. Write header block `B`: generation `g + 1`, pointing to the new TOC.
4. **Sync.** The commit is durable when this returns.

**A failed write or sync.** If any write, length change or sync fails, the commit is not
acknowledged and the writer is **poisoned**: it gives the file the length it had before
what is not committed (after its last commit, or when it was opened), does nothing more,
and the file must be opened again to go on. That cut frees the disk that a commit
filled; it is not made once the commit has begun step 3, since that commit may then be
the file's state, and when it fails the bytes stay past the committed end, where § 7
allows them. It fails on Windows while a process, the writer's own among them, maps the
file: the next commit writes over those bytes. In particular a sync that returned an error is never retried and then
trusted: after a failed `fsync`, Linux may mark the dirty pages it could not write
clean, report success on the next call, and keep serving from the page cache bytes that
never reached the disk (the "fsyncgate" behaviour; Rebello et al., *Can Applications
Recover from fsync Failures?*, USENIX ATC 2020). So reopening is not "reading what is on
the disk". The protocol is safe anyway: a commit rewrites, whole, every byte after the
committed end it relies on (sections, padding, TOC and its padding, header block), and
relies on bytes before the committed end only through syncs that succeeded. Whatever the
page cache holds of a failed commit lies past the committed end of the commit the file
reads as, and the next writer writes over it.

When `g` is 2^64 − 1 there is no next generation: the writer refuses to commit and
writes nothing (generations never wrap; a wrapped one would be a commit that is not the
file's state). At one commit per microsecond that takes 584,000 years; the rule exists
so that a damaged or hostile header cannot make a commit look successful.

**After a fallback.** A file opened at an older commit (§ 7: the newest TOC unusable, or
a header block unreadable) is not updated unless the caller asks for it explicitly
(`Writer::update_recovered`): its committed end is the older commit's, so the first
commit writes over the newer commit's sections and TOC, and step 3 over the header
block that may have held it. That newer commit may be intact but for one bad sector; a
writer must not destroy the only copy without being told to.

A new file is created the same way: length set to 0, then to 8192 (two zero header
blocks), sections, then steps 1–4. It is written under a temporary name
(`NAME.eg.partial`, `docs/ux-contract.md` C-1) and renamed to `NAME.eg` only after
step 4, and the directory that holds it is then synced so that the rename survives a
power cut (`everygraph_io::persist` does both; on Windows, where a directory cannot be
synced, the rename is durable once the file system commits its journal). Compaction
ends the same way.

**What a crash leaves.** Whatever happens at any instant — the process killed, the
machine losing power, any write before a sync lost, reordered or torn at any byte:

- Before step 3 reaches the disk whole, both header blocks are as they were: the file
  reads as the previous commit, byte for byte, because no byte of it was written. A
  torn step 3 fails block `B`'s hash and is ignored.
- Once step 3 is on the disk whole, the file reads as the new commit, whose sections
  and TOC were made durable by step 2 before step 3 was written.
- So at every instant the file reads as one of the two commits, every section of that
  commit matches its hash, and no section any earlier commit held has changed.
- What remains of an interrupted write is bytes past the committed end, which no commit
  refers to; the next writer writes over them and step 1 cuts off any excess.
- After step 4 returns, the new commit survives any crash.

Removing a section is a commit whose TOC no longer lists it; its bytes stay until
compaction. Replacing a section is a removal and an addition under the same name. A
writer may commit several times in one session (the three cached phases of `map`,
ux-contract § 5.1): each commit is a generation, and a crash leaves the file at the
last one that reached the disk.

These guarantees are tested step by step in `crates/everygraph-format/tests/all/container.rs`:
a sink records every write, length change and sync, and at every step every image the
sync model allows is checked — everything, nothing, every prefix, every suffix (the
writes issued first lost, later ones kept), each write alone, each write torn after
1 byte, half way and all but the last byte (a header write after every one of its 128
bytes), each write replaced by garbage rather than zeros, each pair of writes alone,
random subsets torn by 512-byte sector or turned to garbage. Two sequences are checked
the same way: a crash (everything written, nothing, or one pending write whole or torn
half way, or a header write turned to garbage), then a second update from the crashed
image, which crashes at every step; and a commit to a file opened at an older commit (a
damaged newest table), which crashes at every step and must leave the older or the new
commit. The writes of one unsynced window never overlap, so applying any subset of them
in program order covers every order in which they could reach the disk. That model is argued, not measured on
hardware. A real `kill -9` of a writing process (`crates/everygraph-io/tests/all/container.rs`)
tests process death only: the page cache survives it, so it produces the "everything
written" image, never a lost or torn write.

**A lost write.** A disk that acknowledges a sync and still loses a write before it is
outside this model. The reader detects most such losses: a lost table of contents fails
its hash and the reader falls back (§ 7); a lost section fails its hash in a deep
verification. One loss is not detected: if the header block write of the newest commit is
lost after step 4 returned, the other block still holds the previous commit, whole, and
the file reads as that commit with no sign that a newer one was acknowledged. Detecting
it would need a record of the newest generation outside the file.
`crates/everygraph-format/tests/all/faults.rs` loses each write of a run in turn and checks
that the file reads as one whole commit or that the reader reports the damage.

## 9. Compaction

Compaction writes a new file holding exactly the sections of the newest commit (same
names, kinds, codecs, hashes and provenance references; provenance records first, then
in the order of the original offsets), as one commit of generation 1. Every section is
checked against its hash while it is copied: a damaged section stops the compaction,
which never makes damage look whole. The new file is written under a temporary name and
persisted over the original (§ 8); the original is not modified, so a crash during
compaction leaves it as it was.

What compaction reclaims is the file's length minus the bytes the newest commit uses
(the header blocks, every section and the TOC, each with its padding): sections removed
or replaced, older TOCs, and bytes of writes never committed. A reader can compute it
from the TOC alone (`Container::reclaimable_bytes`).

## 10. Versions

- **Major version.** A reader refuses a major version it does not know, in either
  header block whose hash matches (§ 2, § 7). A new major version is needed when a
  reader of the previous one would misread the file.
- **The block hash stays in every major version:** bytes 96–127 of a header block are
  the unkeyed BLAKE3 hash, 32 bytes, of bytes 0–95. A reader of an older major version
  recognizes a newer block only through that hash; without it, it would read the block
  as torn and a 1.x writer could overwrite the newer commit. A later version may add
  header fields after byte 128 under a hash of its own.
- **Minor version.** A reader reads every minor version of its major. A new minor
  version may only add what an older reader can ignore: kinds, codecs, optional feature
  bits, longer TOC entries, meanings for reserved fields. A writer does not update a
  file whose minor version is newer than its own (it could not keep what the newer minor
  added); it may update an older one, and writes its own minor version.
- **Required features.** A bit set in the header: a reader refuses a file in which a
  bit it does not know is set, without falling back to an older commit. This is how a
  later version adds something that must be understood (a section kind without which
  the graph would read wrong). None are defined in 1.0. Bit 0 of the required
  features, `segments`, is reserved: it is set exactly when the graph of the file is the
  union of more than one adjacency run (§ 13). A file without it is read as today; a
  1.0 reader refuses a file with it, rather than read the base run alone and return an
  older graph. Setting it only when segments exist keeps every unsegmented file
  readable by 1.0 readers. Bit 0 goes with kind 6: a file holds the segment manifest
  (kind 6, `segments`) exactly when it sets bit 0, and a reader that finds one without
  the other treats the file as damaged.
- **Optional features.** A bit set a reader may ignore; writers keep the bits they find.
  None are defined in 1.0.
- **Unknown kinds** are listed and skipped — only kinds the reader does not know; the
  kinds 1.0 defines, 2–5 above all, are read by every reader that reads the graph (§ 5).
  A kind added after 1.0 that defines the graph (and so changes what its identity is
  computed over, § 6) is announced with a required feature bit.
  **Unknown codecs** make a section unreadable but not unverifiable (§ 5).

## 11. Memory maps and concurrent use

A writer only ever writes the header block of step 3 and bytes at or after the
committed end, and only ever shortens the file to the TOC's padded end or, after a
failure, to its length of before (§ 8), each at or after the committed end of every
earlier commit. So for a reader of any earlier commit, the bytes from 8192 to that
commit's committed end never change while it reads.

That is what makes reading during an update safe, under the invariant of
`design/DECISIONS.md` ("Memory-mapped files are read through a safe constructor"): a
reader that maps a graph file maps only the range from 8192 to the committed end of the
commit it opened (`Container::stable_range`,
`everygraph_io::MmapSource::from_file_range`), and keeps the header and the table it read
before mapping (`Container::with_source`): reading the header blocks again could find a
newer commit, whose sections lie past the map. A map of the whole file is not safe
against a commit by someone else: step 3 changes 128 bytes it covers, and step 1 may cut
off an uncommitted tail it covers (touching those pages then ends the reader with
`SIGBUS`). Within one process, `everygraph_io::FileSink` refuses each write or length
change that would reach a mapped range (`ResourceBusy`): a commit goes through beside a
map of that range, and on Unix fails beside a whole-file map (on Windows there is no such
guard). A map reads the file's length and registers its range in one step, so no sink of
the process can shorten the file between the two. Windows refuses to shorten a file that
another process maps: there step 1 leaves the bytes past the new committed end in place,
which § 7 allows and a later commit or `compact` removes.

One writer at a time: two writers appending to one file at once would write over each
other's sections. The container itself does not lock. `everygraph_io::FileSink` holds an
exclusive lock on its file while it lives (`File::try_lock` on Unix; on Windows the share
mode, since `File::try_lock` there would stop readers too), and a second sink, in this
process or another, is refused with `ResourceBusy` without waiting. The lock is on the
open file, not on its name: a compaction in place holds a `FileSink` on the original
until the rename over it has returned, and a sink that finds the name pointing to another
file once it holds the lock opens it again. On Unix the lock is advisory: a program that
does not take it is not stopped. The operating system releases it when the writer dies,
so a crash leaves no stale lock.

## 12. Decided here

- **Two self-contained header blocks, alternated**, rather than one header rewritten
  in place: a single 4 KiB block rewritten during a power cut could be torn, and with it
  the only pointer to the TOC. Each block is in its own 4 KiB page, so that even a
  drive that rewrites a whole 4 KiB sector to change 128 bytes cannot damage the other.
  The cost is 4 KiB per file and one more check on open.
- **A header block counts only when its own hash matches**, and the version check
  runs on such a block. Two crashes in a row can otherwise make a file unreadable while
  an older commit is intact: a power cut leaves garbage in one block, and the next
  commit to that block is torn after its byte order, beside a major version from the
  garbage. Production copies of a header do the same: ZFS opens the uberblock of the
  highest transaction group among those whose checksum verifies, and btrfs-progs'
  `super-recover` takes the superblock copy of the highest generation among those whose
  checksum verifies. The cost is that a later major version keeps the block hash where
  1.0 has it.
- **The TOC is the last committed item**, so the committed end follows from the header
  alone and a writer never needs to search for free space.
- **Hashes are checked on use, not on open.** Opening a 15 GB file reads 4 KiB and the
  TOC; `verify` reads everything.
- **Fall back to the older commit** when the newest TOC cannot be used — read errors
  included — and say so, rather than refuse the file: a lying disk or a bad sector then
  costs the last commit, not the graph. Writers do not follow a fallback without
  consent (§ 8), so reading the older commit never destroys the newer one.
- **Names sorted in the TOC**: look-up by binary search and uniqueness checked in one
  pass, with no hash table in the format.
- **The name area is the names concatenated, nothing else**: a TOC of 16 MiB then holds
  at most 16 MiB of names. Letting names overlap (as a first draft did) let a 9 MB TOC
  hold 258 MB of distinct names (review of PR #170).
- **No provenance on provenance records**: references then always point from sections
  to records, and a copy can write every record first; a chain or a cycle of records
  is not expressible.
- **Generations do not wrap**, and 0 is never valid.
- **Provenance records are sections** referred to by entry index, not fields of each
  entry: one record serves many sections, records are hashed like everything else, and
  the TOC stays small.
- **Provenance in a fixed binary layout**, not JSON: the format crate takes no JSON
  dependency, and a reader in any language parses it with length-prefixed reads.
- **BLAKE3 from the `blake3` crate with its `pure` feature**: no C or assembly to build
  on any target (wasm32 and i686 included). That forgoes its AVX-512 and NEON
  assembly; hashing runs on its Rust SSE4.1/AVX2 code on x86 and portable code
  elsewhere. Hashing is on the path of writing sections and of `verify`, not of
  reading.
- **Single file for every state of a graph, in-progress builds included** — ADR 0027.
- **Results are found by name, then checked against their record.** The name holds a
  hash of the key, so a look-up is one binary search in the TOC and one record read,
  however many results the file holds; comparing the record with the key means a name
  written by another program is never trusted alone.
- **A result of many arrays is one result with parts**, not many results: one key, one
  record and one look-up find all of it, and replacing it cannot leave a stale array.
  The adjacencies of parts have kinds of their own (11–13) rather than kinds 2, 3 and
  5, so that no reader takes one for the graph's.
- **The graph identity is a digest of the logical graph, computed at build** (§ 6), not
  a hash of the encoded sections. A codec change, a re-encoding of long lists, `compact`
  or an added column then keeps every stored result and every map's `source.graph`
  (`egmap.md` § 2.2). Iceberg and Delta key snapshots by their logical content and mark
  a compaction as not changing data. Readers take the digest from the record, so opening
  a file and looking up a result read no list; the build pays one more pass over its
  out-adjacency, and `verify --deep` hashes the lists it decodes anyway.
- **Columns are outside the identity, each with a digest that results name as inputs**
  (§ 6, "Lineage"), so a changed column makes stale only the results that read it.
- **Results are stored as Arrow columns** with a descriptor and a null rule (§ 6), the
  form of the property columns, rather than EGRES values with a descriptor added. One
  column encoding has one reader, one fuzz target and one checker, and Arrow tools read
  results without Everygraph. Exploratory A/B in PR #516 (an in-memory file, f64
  values, one thread, interleaved, median of 7 to 101 runs, on a loaded machine): reading every value costs
  the same or less in the Arrow form (0.78× to 0.93× of EGRES from 2^20 to 2^27
  values; 1.28× at 1,000 values, 3 µs either way); a look-up costs 1.6 to 3 µs more,
  for the layout section and the check of the Arrow framing. No cost decides against
  the simpler format.
- **The cache key holds the algorithm's version, not the engine's.** An upgrade that
  does not change an algorithm keeps its stored results; one that does changes the
  version and so the key (`docs/api-sketch.md` § 2.10).
- **One writer at a time is a lock that refuses, not one that waits**
  (`design/DECISIONS.md`, "A second writer on a graph file is refused"). On Windows it
  is the share mode of the writer's open (no other handle may write), not
  `File::try_lock`: that is `LockFileEx`, a mandatory lock, under which readers in
  other processes could not read the file either.
- **The identity of a segmented file is a chain over its batches** (§ 6), not a hash of
  its current runs. Merging is a physical change; it keeps every result's bits (ADR 0028,
  S4), so it must keep the identity those results are keyed by. Iceberg and Delta make
  the same choice: a compaction is marked as not changing data, and data sequence
  numbers survive rewrites.
- **Segments are reserved now, built later** (§ 13): required bit 0, the `seg/` names,
  kind 6 and the identity chain cost nothing in an unsegmented file, and let
  appends (#111) arrive without a new major version
  (`docs/research/sota-dynamic.md` § 0.2). One commit may add a segment and drop the
  runs a merge replaced; a reader of an earlier commit keeps reading those runs (§ 11).

## 13. Segments (reserved; not implemented in 1.0)

A segmented file holds a base run and segments `1 … k`, each a complete set of graph
sections (adjacency out and in, `.events`, columns, dictionary extension) over the node
ids `0 … n_i − 1` known after it. The manifest (kind 6, name `segments`) lists, per
segment: number, level (compaction tier), node count after it `n_i`, pairs, events,
`t_min` and `t_max` of its events in the time column's unit (absent without a time
column), the input fingerprints, and the hashes of its sections. The graph of the file
is the union of the events of all runs; a pair's aggregates are computed over its
events in every run. Appending writes one segment and commits; merging writes a merged
run and commits a TOC without the runs it replaces; `compact` reclaims their bytes.

The manifest also records `id_0` and, per batch, its **batch digest** (§ 6, "Graph
identity"), written once at the append and copied unchanged by every merge and compaction.
An edge id is assigned once: the edge id of an event is its run's first edge id plus its
position in the batch's input order; merges and compaction copy it, and a retracted event
leaves a gap (ADR 0028, S7; `eg-columns.md` § 6).

What 1.0 fixes of this, and nothing more: a file with segments sets required bit 0
(§ 10), names its segments' sections `seg/NNNNNNNN/…` (§ 4), stores the manifest as
kind 6, records a batch digest per batch, and gives results the chained graph identity
of § 6. The manifest's byte layout, the
merge policy and the reading rules are specified with the issue that builds segments.
