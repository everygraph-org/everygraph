# The `.eg` container: byte layout, format 0.2

A graph file holds named, content-hashed **sections**: the parts of the graph (adjacency,
identifier dictionary, columns) and what is derived from it (in-adjacency, results, hierarchy,
layout). The container says where each section is, what it is, how to check it and how it was
made, and how sections are added without risk to what the file already held. Nothing in a
section refers to the container. The format of each section is in its own document:
`eg-adjacency.md`, `eg-columns.md`, the module `everygraph_ingest::ids` for the dictionary, and
§ 6 for results.

`crates/everygraph-format/src/container/` and `src/identity.rs` write and read this format.
`tools/eg_container.py` is an independent reader, made from this text alone. The decisions are in
ADR 0007 (the container), ADR 0027 (one file, in every state) and ADR 0033 (results).

## Status

The format is not frozen, and no release freezes it (#273). It has a **number**, `0.2` in this
text, which goes up with each change after which a build would not write the same file (§ 10). The
code writes and reads that number only: a file of another number is refused with both, and is
built again from its data.

Contents: 1 Conventions · 2 Header blocks · 3 Sections · 4 Table of contents ·
5 Kinds and codecs · 6 Provenance records · 7 Reading · 8 Updating · 9 Compaction ·
10 Versions · 11 Memory maps and concurrent use · 12 Decided here · 13 Segments
(reserved, not built).

```
offset 0      header block 0   (4096 bytes; 128 used)
       4096   header block 1   (4096 bytes; 128 used)
       8192   section          at a multiple of 4096, then the values that check it (§ 3.1),
                               and zero bytes to a multiple of 4096
              section …
              table of contents (at a multiple of 4096, then ≥ 16 zero bytes to the next one):
              the last committed item
              … bytes left by a write that was never committed (none in a clean file)
```

---

## 1. Conventions

- All integers are little-endian. Offsets and lengths are `u64` and count bytes from
  the start of the file.
- Floating-point values are IEEE 754 binary32 or binary64, little-endian. Result and
  derived sections store NaN only as the canonical quiet NaN (`0x7FC00000`,
  `0x7FF8000000000000`) and never −0.0, which is written as +0.0: the same result is
  then the same bytes, and the same hash, on every platform (`numerics.md`, R10). This is a
  rule for the writers of those sections; the container does not inspect them.
- **BLAKE3** is the BLAKE3 hash function (O'Connor, Aumasson, Neves, Wilcox-O'Hearn,
  2020) in its default mode (not keyed, not derive-key), with the standard 32-byte
  output.
- **XXH3-64** is the 64-bit XXH3 hash function (Collet, version 0.8 of the xxHash
  specification) with the seed 0 and the default secret, stored as a little-endian `u64`.
- An **item** is a section, with the values that check it (§ 3.1), or a table of contents. The
  **padded end** of a table of contents of length `len` at `offset` is
  `ceil((offset + len + 16) / 4096) × 4096`: the first multiple of 4096 at least 16 bytes after
  its last byte. That of a section is in § 3.1.
- "Reserved" fields are written as zero and **ignored** by readers.

## 2. Header blocks

The file starts with two **header blocks**, block 0 at offset 0 and block 1 at offset
4096, each 4096 bytes. Each block is a complete header on its own. A commit writes one
of them; the other holds the commit before (§ 8). Bytes 128 to 4095 of each block are
zero and are not read.

```
offset  size  field
0       8     magic              89 45 47 52 41 50 48 0A  ("\x89EGRAPH\n")
8       4     byte order         0x0A0B0C0D (bytes 0D 0C 0B 0A)
12      2     major version      0 until the format is frozen
14      2     minor version      2: until then, the number of the format (§ 10)
16      4     block              0 or 1: which block this is; must match its position
20      4     reserved
24      8     generation         1 … 2^64 − 1: the number of the commit this block records
32      8     required features  bit set (§ 10); bit 0 reserved (`segments`)
40      8     optional features  bit set (§ 10); none defined
48      8     TOC offset         where the table of contents starts
56      8     TOC length         its length in bytes
64      32    TOC hash           BLAKE3 of the TOC's TOC-length bytes
96      32    block hash         BLAKE3 of bytes 0 … 95 of this block
```

A block **counts** only when its magic is right and its block hash matches; a reader reads the
version only from a block that counts. A block with the magic whose hash does not match is
**torn**, whatever bytes 8 to 95 hold. A commit cut short writes a prefix of the new block over
what the block held before, and after a power cut that may be garbage. The new magic can then be
beside a version that is garbage, and that block must read as unfinished, not as a file of
another version. Bytes 0 to 15 (magic, byte order, versions) and the block hash (bytes 96 to
127, BLAKE3 of bytes 0 to 95) keep their place and meaning in every version, and nothing else
does. So a reader can always tell a foreign block from a torn one, and say its number.

A block that counts is:

- **foreign** — a file this reader does not read (§ 7) — when its byte order is written
  big-endian (bytes `0A 0B 0C 0D`), or when its byte order is `0x0A0B0C0D` and its major and
  minor versions are not those of the reader's format;
- **valid** when its byte order is `0x0A0B0C0D`, its versions are the reader's, its generation
  is not 0 and its block field is its position (0 at offset 0, 1 at offset 4096; a block
  copied to the other place is not valid);
- otherwise not valid, and treated as torn: no writer writes such a block.

As in PNG, the magic's first byte is not ASCII, to catch a transfer that drops the eighth bit, and
its last is a line feed, to catch a conversion of line ends.

## 3. Sections

A section is a run of `length` bytes at `offset`, where `offset` is a multiple of 4096
and at least 8192, followed by the values that check it, up to its padded end (§ 3.1). Sections
may have length 0. No item starts before the padded end of another: sections, their values and
their padding never overlap, and every section ends, all of these included, at or before the
offset of the table of contents that lists it.

Two things follow. A SIMD decoder may read up to 16 bytes past the end of any section
and see zeros, inside the file. And every section starts on a 4 KiB boundary, so that
direct I/O and memory maps can address it without copying.

The container never needs a whole section in memory: hashes are computed in pieces, and
sections are read by position. The format of a section says what a reader of it must hold; no
single allocation is above 2 GiB, for wasm32 (ADR 0002).

### 3.1 Blocks

The bytes of a section are checked in **blocks** of 4096 bytes, the last one as long as what is
left. Each has a **value**, XXH3-64 of its bytes. The values are read in **pages** of 4096 bytes
too, 512 values each, the last one as long as what is left, and each page has a value of its own.
After a section of `length` bytes at `offset`:

```
at                                    size  what
v = ceil((offset + length + 16) / 8) × 8
          from the section's end to v       zero bytes, at least 16
v                                     8 n   the values of the n = ceil(length / 4096) blocks
v + 8 n                               8 m   the values of the m = ceil(8 n / 4096) pages
padded end                                  zero bytes to here:
                                            ceil((v + 8 n + 8 m) / 4096) × 4096
```

The entry of the section in the table of contents (§ 4) holds the **hash of its values**: XXH3-64
of the 8 m bytes of the values of the pages, so of no byte when the section is empty. So each
byte that a reader uses is checked through a chain, from the header block: the block hash, the TOC
hash, the hash of the values, the value of a page, the value of a block.

A reader that checks blocks holds the values of the pages, and a bit for each block that it has
checked: 1/32,768 of the section, 0.4 MB for 12 GB. It reads a page of values, 1/512 of the
section, only when it first checks one of the 512 blocks of it. A writer makes the values while
it writes the section, in the same pass, and holds 8 bytes for each block until it has written
them.

## 4. Table of contents

The table of contents (TOC) lists the sections of one commit. It is stored at a multiple
of 4096, and zero bytes follow it to its padded end (§ 1); its length is exactly
`32 + n × 80 + names length`.

```
offset  size  field
0       8     magic          "EGTOC\0\0\0"
8       4     entries        n
12      4     entry size     80
16      8     names length   bytes of the name area
24      8     reserved
32            n entries of 80 bytes each, sorted by name
              the name area: names-length bytes
```

An entry:

```
offset  size  field
0       4     kind         what the section holds (§ 5); never 0
4       2     codec        how its bytes are encoded (§ 5)
6       2     reserved
8       8     offset       a multiple of 4096, at least 8192
16      8     length
24      32    hash         BLAKE3 of the section's length bytes (nothing that follows them)
56      4     name offset  into the name area: the sum of the name lengths of the
                           entries before this one
60      4     name length  1 to 1024
64      4     provenance   the index (0-based, in this TOC) of the entry holding the
                           provenance record of this section, or 0xFFFFFFFF for none
68      4     reserved
72      8     values       the hash of the values of its blocks (§ 3.1)
```

- A **name** is 1 to 1024 bytes of UTF-8, unique in the TOC. Entries are sorted by name,
  bytewise and strictly increasing, which also proves the names unique. Names are not
  interpreted by the container; the graph layer gives them meaning
  (`adjacency.out.index`, `ids.keys`, `results/…`).
- Names that begin with `seg/` are reserved for segments (§ 13). They go with required bit 0, as
  kind 6 does (§ 10). A file that holds one without that bit breaks a rule (§ 7), and a file
  with the bit is refused, so no reader, writer or compaction meets such a name in a file that
  it accepts. No writer writes one.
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

The **kind** says what a section's bytes are. The specification that defines them assigns it. A
reader that does not know a kind lists the section, can verify and copy it, and otherwise
ignores it. A section that a reader *must* understand to read the file correctly is announced
with a required feature (§ 10), not by its kind.

Kinds 2 to 5 define the graph and are not optional for a reader that reads the graph. An adjacency
says in the flags of its index whether it has `.events` (`eg-adjacency.md` § 3). Kinds 7 to 9 hold
columns (`eg-columns.md`): a reader that reads a property column reads its sections of all three
kinds, and one that uses no column may leave them unread.

| Kind | Meaning | Specified in |
|---|---|---|
| 0 | not allowed | — |
| 1 | provenance record | § 6 |
| 2 | compressed adjacency, index | `eg-adjacency.md` § 3 |
| 3 | compressed adjacency, data | `eg-adjacency.md` § 1 |
| 4 | one section of an identifier dictionary (the name, `ids.*`, says which) | `everygraph_ingest::ids` |
| 5 | event offsets of an adjacency (`<name>.events`): where each pair's events start, for graphs that keep repeated pairs as events | `eg-adjacency.md` |
| 6 | segment manifest (`segments`, one per file); reserved, never written | § 13 |
| 7 | a property column, or a column of a result: a complete Arrow IPC file (`<scope>/arrow/<column>`, `<result>/arrow/<column>`) | `eg-columns.md` § 3, § 6 here |
| 8 | the layout of a property column (`<scope>/layout/<column>`) | `eg-columns.md` § 4 |
| 9 | the statistics of a numeric property column (`<scope>/stats/<column>`) | `eg-columns.md` § 5 |
| 10 | typed values (EGRES): the section and the typed parts of a result with parts | § 6 |
| 11, 12, 13 | an adjacency that is part of a result: its index, data and events, laid out as kinds 2, 3 and 5; it is not the graph's | § 6, `eg-adjacency.md` |
| 14 | the statistics of an adjacency (`<name>.stats`): counts of its lists that a planner reads without a pass over them; optional | `eg-adjacency.md` § 3.3 |
| 15 … 0x7FFFFFFF | free, for later specifications | — |
| 0x80000000 … 0xFFFFFFFF | private and experimental use; never assigned | — |

The **codec** says how the stored bytes encode the content. Only 0 is defined: the
stored bytes are the content. The hash and the values of the blocks cover the stored
bytes, so a section with a codec the reader does not know can still be listed, verified
and copied, but not read.

**A codec is a pure function of the input of its section.** No random sample, no clock and no
number of threads chooses a byte: the same input gives the same section on every machine and in
every run. What a coder samples, it samples at places that the input alone fixes. Without this
rule a file could not be checked against a second build, and an unchanged section would get
another hash. It holds for the codecs that a specification of a section defines inside it too
(the node bytes of `eg-adjacency.md`, the front-coded keys of the dictionary).

## 6. Provenance records

A provenance record (kind 1, codec 0) says how the sections that refer to it were made: the
inputs, the parameters, the engine, the times. One record may serve many sections: one build
writes the sections of a dictionary and of an adjacency. A string is a `u32` length followed by
that many bytes of UTF-8; a time is an `i64` count of nanoseconds since 1970-01-01T00:00:00 UTC,
with `i64::MIN` meaning "not known".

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
                             name       string (the name of a file, a URL, a label)
                             bytes      u64
                             modified   time
                             algorithm  string: what the digest is; empty for none
                             digest     u32 length, then that many bytes
              parameters   u32 count, then for each: key string, value string;
                           keys unique and in increasing byte order
```

The record ends exactly at the section's end. A reader refuses a record longer than 64 KiB
before reading it, and no writer writes one: a name of a column is a part of the name of a
section, and a build of many files has one input for all of them (below). So a record is read in
a fixed amount of memory. The operation that writes a record chooses the values, which are text. For
its input file the build writes the algorithm `xxh3-128-first-last-1MiB`: XXH3-128 of the first
and the last MiB of the file, or of the whole file up to 2 MiB, least significant byte first.

Of a folder, a pattern or a table of nodes in Parquet it writes one input: the bytes of all the
files, the latest time, and the algorithm `xxh3-128-parquet-files`. This is XXH3-128 of the number
of files of nodes and then, for each file in order, of its name in the dataset (its length first),
its bytes, its time and XXH3-128 of its last 64 KiB, which hold the footer. When the weight or the
time is read from a folder `day=2024-03-01` of the path that was given, it is then also of that name
and that value (their lengths first), because the names in the dataset do not have them.

**A record holds no path.** The name of an input that is a file or a folder is the last part of its
path, once links are followed; that of a pattern is its last part, as it was given. A graph file is
shared, and the folders of the machine that built it are nobody else's concern. A reader that must
know whether an input is the same one compares the name, the length, the time and the digest.

**The record of the graph** is the one that `adjacency.out.index` refers to. A reader takes the
options of the graph and the names of its columns from it and from no other record. A graph whose
index refers to no record is damaged.

### Graph identity

The **graph identity** names the logical graph that a file holds: its node count, whether it is
directed, and the lists of its out-adjacency (`adjacency.out`) with the multiplicity of each
pair, which is the number of rows of the input that the pair holds (`graph-semantics.md` § 2.4).
It does not depend on how the lists are encoded: another encoding and `compact` keep it. No
other section enters it: not the in-adjacency (a function of the out-adjacency,
`eg-adjacency.md` § 3.2), not the identifier dictionary, not the results, and not the property
columns, except the counts of a summed graph. So adding the in-adjacency or a column keeps every
stored result.

**The multiplicity.** A graph is **summed** when the parameter `duplicates` of its record is
`sum`. The multiplicity of a pair is then its value in the column
`adjacency.out.pair/arrow/edges`: a `uint64` of at least 1 for each pair, without nulls. A
summed graph has no `.events` section. In any other graph the multiplicity is the number of
events of the pair, 1 without a `.events` section, and a column named `edges` is a column of the
user, outside the identity. So the same rows have one identity whether they are kept as events
or summed: the analytic graph is the same (`graph-semantics.md` § 2.4). What counts or reads the
stored edges one by one (`num_edges`, a window) is not a function of the identity, and a result
that depends on it says so in its key.

**Where it is.** The build computes the identity after the id mapping and writes it into the
provenance record of `adjacency.out.index`, as two parameters of 64 lowercase hexadecimal digits:

- `graph`: the identity;
- `graph.sections`: BLAKE3 of the 32-byte hashes of `adjacency.out.index`, `adjacency.out.data`
  and the section that holds the multiplicities, in this order. That section is
  `adjacency.out.pair/arrow/edges` in a summed graph, and `adjacency.out.events`, when the file
  holds it, in any other.

A reader takes the identity from the record, and only while `graph.sections` matches the hashes of
those sections in the table of contents: a record says nothing of bytes written after it. A reader
never computes the identity; `everygraph verify --deep` computes it from the lists and compares.

A file **records no identity** when its `adjacency.out.index` refers to no record or to one
without a well-formed `graph`, or when `graph.sections` does not match. No result is served from
such a file or stored in it, and `verify --deep` finds it damaged: a summed graph without its
column `edges` is one.

A file without `adjacency.out.index` holds no graph. Its identity is that of the graph of no node,
undirected.

**The digest.** With `n` nodes, `P` pairs (the entries of the out-adjacency), `E` rows (the sum
of the multiplicities), `e(v)` the number of entries before the list of `v` (`eg-adjacency.md`
§ 3), and `directed` the parameter `directed` (`true` or `false`) of the same record, which
`verify` also reads:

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

A graph of no node has no group. Neighbours are `u32` while `n` ≤ 2^32, and `u64` from there on; a
graph of this format has fewer than 2^32 nodes. A group holds at most 65,536 nodes, and at most
about 65,536 entries but for one long list. Its bounds are a function of the degrees alone, so no
choice of the encoding moves them, and the build and `verify` hash groups in parallel.

### Column digests

Each property column (`eg-columns.md`) has a **digest** of its values. The build writes it into
the record of the column's section of kind 7, as the parameter `digest.<section name>` (for
example `digest.adjacency.out.pair/arrow/weight`): the digest, then a space, then the 32-byte
hash of the column section it was computed from, each as 64 lowercase hexadecimal digits. A
reader takes the digest only while that hash is the section's hash in the table of contents. A
column written again has no digest until a new record gives one. The columns of the in-adjacency
(`adjacency.in.*`, the values of the out-adjacency's columns in another order) and the columns
of results have none.

For a column of `r` rows whose type has the layout code `c` and parameters `p1` and `p2`
(`eg-columns.md` § 2, § 4; `p1` written as 0 for a dictionary-encoded column, whose code width
is a choice of the encoding):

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

### Lineage

A result's record lists in its `inputs` what it read besides the graph's lists:

- **A property column.** `name` is its column section (`<scope>/arrow/<column>`; for a column of
  the in-adjacency, the same column of the out-adjacency), `bytes` 0, `modified` not known,
  `algorithm` `"eg-column"`, and `digest` the column's 32-byte digest in the file that the
  operation read. The file may have another column under that name when the result is stored: a
  writer does not add a result to a file whose column has another digest.
- **A section of the file,** a stored result above all, in the order in which the operation read
  them (a layout reads a map tree). `name` is the section that it read, `bytes` its length,
  `modified` not known, `algorithm` `"eg-section"`, and `digest` its 32-byte section hash. A
  result in its stored form is read through its columns, so a result computed from one names
  each column section that it read.

An input of another `algorithm` is the fingerprint of something outside the file, such as the file
that a build read, and is not checked here.

A result is **stale** when the file no longer holds one of its inputs as it was:

- a column whose digest changed, that is gone, or that has no digest of its bytes (its record
  cannot be read, or holds no digest of these bytes);
- a section whose hash changed, or that is gone;
- a result whose record cannot be read.

**The check is recursive.** A reader also checks the inputs of the result of every section that
the record names (a section whose record is a result's record, `results/…/<key>.provenance`,
whatever its kind: a column, its layout or statistics, a part), and of theirs, each record read
once. A record need not list what the results that it read have read, and a record written by
another program cannot hide a change below it: a result computed from a result that read a
column is stale as soon as that column changes.

A stale result is never served, and a listing names the inputs that changed. A writer refuses to
store a result whose inputs are not those that the file holds. So a changed column leaves every
result that did not read it served, and a reader checks a result without computing anything
again.

A reader serves a stored result only for a graph with the identity in its key, and only while its
inputs are unchanged.

**Ids are never reused** (ADR 0003). A node or edge id names the same node or edge for the life
of the file. Every stored result is indexed by these ids.

### Results

A result on the whole graph is found by its own provenance record, named `<result>.provenance`,
where `<result>` is `results/<operation>/<key>`. An operation name is not empty and holds no
`/`. The record's operation is the operation (such as `pagerank`), and its parameters are the
result's **cache key** and the **facts of its run**.

The key is:

- `graph`: the identity above;
- `version`: the version of the operation's algorithm, in decimal, which each operation has in its
  registry entry. It is not the engine's version, which is the record's `engine`;
- `deterministic`: `true` or `false`;
- every parameter of the call that can change the result, `seed` and `precision` included; never
  the memory budget, the thread count or the scratch directory;
- the descriptor of its columns (below).

The facts are the parameters whose names begin with `run.` (below). No key parameter takes such
a name.

`<key>` is 32 lowercase hexadecimal digits: the first 16 bytes of BLAKE3 of the record encoded
as above with only its operation and key set (engine empty, times unknown, no inputs, no fact).
A reader looks a result up by that name. It serves the result only when the record's operation
and parameters, its facts aside, are exactly the key that it asks for, the file's identity is
the key's `graph`, and the result is not stale. The name alone is never trusted.

A look-up reads the record, the records of the columns that it read, and the first bytes of the
result's sections, each checked as § 7 says, and not the rest of the values. Storing a result
under a key already stored removes its old sections and record in the same commit.

### The stored form of a result

A result is a set of named, typed columns over a domain (ADR 0033). Each column is stored as a
property column (`eg-columns.md` § 3 to § 5), in the sections `<result>/arrow/<column>`,
`<result>/layout/<column>` and `<result>/stats/<column>` (kinds 7, 8 and 9), each referring to
the result's record. Their bytes, types, nulls, statistics and checks are those of
`eg-columns.md`: one reader serves property columns and results, and pyarrow and Polars read a
result as they read a column. One limit is lower: the layout section of a column of a result is
at most 64 KiB, about 1,600 batches, where that of a property column may be 16 MiB. A reader
refuses a longer one before it reads it, so it opens a result with a small fixed amount of
memory for each column.

No other section is named `<result>/…`, and no section is named `<result>`. Every column of a
result has the same number of rows: one per node of the graph, in graph order, for the domain
`nodes`; one for the domain `one`. A column of node ids holds no id at or past the graph's node
count (its statistics say so). The order of the columns is the operation's (its registry entry):
the key does not fix it.

The domains, the roles and the parameters under `schema.` are those below, and there is no other. A
result whose record cannot be read, or holds a descriptor that breaks these rules, is listed as
damaged, and the other results are listed still. A result whose key a reader asks for, and whose
columns are not of the types that the operation's schema gives (a column of node ids aside,
`uint32` or `uint64`), is damaged. `everygraph verify --deep` decodes every provenance
record once.

- **The column descriptor** is the Arrow field of each column (name, type, nullable) and,
  in the record's parameters, `schema.domain` — `nodes`, `pairs`, `levels`, `rows` (the
  node-keyed rows and groups of ADR 0033) or `one` — and for each column
  `schema.column.<name>`: `node` (a node id of the graph), `group` (the group key of a
  row) or `value`. They are part of the key: the schema is a function of the operation
  and its parameters (ADR 0032), so they add nothing that the call does not fix.
- **Node ids** are `uint32` while the graph has fewer than 2^32 nodes and `uint64`
  otherwise; every reader accepts both for a column of node ids, and returns
  them to the user as u64-capable ids (ADR 0003, ADR 0033).
- **The null rule.** A row of a dense domain (`nodes`, `pairs`, `levels`, `one`) holds a
  value in every column, unless the column's field is nullable: a null then means that
  the row has no value (a node that a traversal did not reach), never a sentinel. A row
  of `rows` holds its `node` and `group` columns, never null, and a null in a `value`
  column for which it has no value. A node absent from a `rows` result has no row. A
  `rows` result has at least one column of node ids; every result has at least one
  column.
- Floating-point values follow § 1: canonical NaN, no −0.0.
- **The facts of its run** are parameters of its record under `run.`, with values written as the
  other parameters are (counts in decimal, reals as Rust's `{}`, `true` or `false`). They never
  enter the key, and a look-up ignores them: a record with facts is found by the same key as one
  without. A writer refuses a key parameter under `run.` or `schema.`. The facts that the
  operation's entry declares are under their names (`run.iterations`, `run.converged`,
  `run.components`). The executor's are under names that no entry's fact takes:

  | Fact | Value |
  |---|---|
  | `run.regime` | `in_memory`, `mapped` or `streamed` |
  | `run.read_mode`, `run.resident_share`, `run.threads` | how the run read its lists, and its threads |
  | `run.reserved.<purpose>` | the peak bytes of each purpose of its budget |
  | `run.memory.estimate`, `run.memory.peak` | the plan's estimate and the budget's peak |
  | `run.memory.untracked` | the most bytes that the process's allocator held beyond the ledger |
  | `run.passes.counted`, `run.passes.made` | passes |
  | `run.bytes_read`, `run.read_ns` | bytes read, and the wall time during which a read of the stream was under way |
  | `run.fixed_ns` | from the start of the call to its first phase |
  | `run.adaptation.<n>.pass`, `.what`, `.why` | the `n`-th change at a pass boundary, from 0 |
  | `run.wall_ns`, `run.cpu_ns` | wall time, and the processor time of the threads of the call's pool from the first phase on |

  A fact that was not measured is absent, never 0: a `run.cpu_ns` of 0 was measured, below the
  clock's resolution. No fact holds a predicted time. A reader that does not know a fact ignores
  it.

### Typed values

A section of kind 10 is the section, or a typed part, of a result with parts (below). Whether
these move to columns as every other result is open (#1059). It holds:

```
offset  size  field
0       8     magic        "EGRES\0\0\0"
8       4     value type   1 u32, 2 u64, 3 f32, 4 f64
12      4     reserved (§ 1)
16            the values, little-endian; (length − 16) is a whole number of values
```

The values start 16 bytes into a section that starts at a multiple of 4096, so a memory
map serves them aligned for their type.

### Parts of a result

A result that needs more than one array (the levels of a community hierarchy,
`eg-communities.md`) keeps the others as **parts**: sections named
`<result>/<part>`, where `<part>` is not empty, each referring to the result's own record.
A part holds typed values (kind 10, with the layout above) or an adjacency (kinds 11, 12
and 13, named `<part>.index`, `<part>.data` and `<part>.events`, with the layouts of kinds
2, 3 and 5; the events give each entry's weight). A reader finds a part only through its
result, and serves it only when it refers to the result's record. Storing a result under
a key already stored removes the old parts too, in the same commit. A part is not itself
a result: a listing of results counts its bytes with its result's. The adjacency of a
part is not the graph's: `verify --deep` checks its structure as for kinds 2, 3 and 5, and
that its lists are symmetric, loops allowed.

### Other parameters

These keys are conventional, so that every operation writes them the same way.

The build writes on the record of an adjacency's sections:

- `directed` (`true` or `false`) and `self_loops` (`drop` or `keep`), which `everygraph verify
  --deep` checks the lists against (symmetric lists, no loop);
- `order`, the rule of the order of the nodes: `sorted-key` or `first-appearance`
  (`graph-semantics.md` § 2.3);
- `isolated_kept` and `isolated_dropped`: the nodes with no edge that are in the graph, and
  those that the build dropped;
- `multiplicity.max` (`eg-columns.md` § 6), and the options and the counts of the reading
  (`graph-semantics.md` § 2).

An operation writes `seed`, the seed of a randomized run, and the fact `run.weight_scale`, the
exponent of its fixed-point weights (`eg-communities.md` § 1). Reserved, and written by nothing
yet, are `numerics` and `libm`, the versions of the rules and of the maths library of
`numerics.md` (#451).

Counts and seeds are written in decimal. A floating-point value is the shortest decimal that reads
back to the same bits (Rust's `{}`), never one with a fixed number of digits.

A set of nodes in a result's key (`personalize` of PageRank) is written as its count, the word
`nodes`, and the first 16 bytes of the BLAKE3 hash of its node numbers in order, each 4 bytes
little-endian, in lowercase hexadecimal (32 digits). Two sets of one count have two keys.

The parameter `weight` is `pairs` when each pair weighs 1 (the keys of `eg-communities.md` leave
it out then), `edges` when it weighs its number of
edges, or for a column of the edges the word `column`, a space and the column's name, so that a
column named `edges` has a key of its own. A result that depends on a column of the pairs (the
one that `weight` names, or with `edges` the column `edges` of a graph read with
`duplicates="sum"`) names the column's section in the out-adjacency as an input.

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

**Falling back.** If the TOC of the newest valid block cannot be used — its hash does not match,
it breaks a rule below, it lies outside the file, or the source fails to read it — and the other
block is valid, a reader opens that older commit instead and says that it did. The update
protocol never produces such a file; a disk that acknowledged a sync that it had not performed,
a bad sector, or a failing network can. A read error counts as damage here, because a reader
cannot tell a bad sector from a passing failure. If one block was unreadable and the other is
used, the reader says so too: the unreadable block may have held a newer commit. A reader says
it fell back whenever the block it used is not the first in the order of step 3 — on a tie whose
block 0 is unusable as well — so that a writer needs consent before overwriting the other (§ 8).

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
padded end, § 8), and every padding byte, after sections, after their values and after the TOC,
is zero.
Opening checks neither (it reads only the header and the TOC); verification checks
both. Verification also checks bytes 128 to 4095 of both header blocks. The other
block — not the one the file reads from — holds a valid header, or is empty in a file of
generation 1. Any other block is damaged, or a commit was cut short while it was being
written, which no reader can tell apart: the newest commit may be lost. It is lost too where the
file holds the whole table of contents of a later commit past its committed end (§ 8), whatever
the header blocks say: with two valid blocks, or in a file that reads as generation 1 and has an
empty one. Verification looks for that table from the end of the file back, over the 16 MiB that a
table can have, and what it reads of tables is 16 MiB at most. When a later table is there,
or the newest one is unusable, verification names the lost generation, the one after that of the
commit that it reads. In each of these cases what the file reads as may be whole, and the file is
not intact: verification says both. Bytes past the committed end that hold no such table are those
of a write that no commit acknowledged (§ 8), and nothing is lost with them.

A table is that of a **later commit** when each of its sections that starts before the committed
end is a section of the commit that the file reads as, with the same name, offset, length and
hash: a later commit writes from that end on. The table of an older write, which stays past the
end where the system refused to cut the file (§ 11), is not one: it has a section, before that end,
where the commit wrote another section or its table.

**A commit that is being made** leaves for a moment what a lost one leaves (§ 8, between steps 1
and 4). So a reader that finds a lost commit first asks if somebody writes to the file (§ 11), and
then reads the header blocks and the table again:

- Nobody writes to it, and it finds the same: the commit is lost.
- It finds nothing: the commit is done, and the file is what the reader read, or newer.
- A writer is there, or nothing tells if one is (a file system without locks): it waits a moment
  and reads again. What it then still finds is **not settled**. It says that another program may be
  writing to the file, and that nobody knows of the newest commit; it calls the file neither
  intact nor damaged, and it does not tell to put a copy back.

**A block is checked at its first read.** The first time that a process reads bytes of a section,
it checks each block that holds one of them against its value, and the page of that value against
the value of the page, before it uses a byte. What does not match is **damage**: the reader ends
what it does with an error that names the section (`CorruptFile`), and gives no number that came
from the file. A block that was checked is not checked again. This holds for every reader of the
format, of every kind of section, whether the file is mapped or read by position. A reader that
reads less than a block still reads and checks the whole of it. The bytes past the end of a list,
that a SIMD decoder loads and does not use (§ 3), are not checked.

What this finds: any change of the bytes that a reader uses, by a disk, a network, a copy or a
program, since they were written. A change of a block is missed with probability 2^-64: the value
is a checksum, and not a signature, so it does not stop a person who changes the file on purpose.
Neither does the BLAKE3 hash of a section, which whoever changes the file can write again; what
such a file can do is bounded below. What this does not find: a change after the check, in
memory, in a file that another program writes under a map (§ 11), or on a drive that the same
process reads a second time; and a change made before the writer had the bytes.

**What `everygraph verify` reads.** Usually, every byte of the committed state: each section
against its BLAKE3 hash and against the values of its blocks, these against the hash of the
table, and the padding. With `--deep`, the rules of each section and those between them too. With
`--quick`, what opening the file reads, and nothing of the data. The bytes of the file that no
section of the commit holds (§ 9) are part of nothing, and no reader reads them.

A section that is read whole at once, such as a provenance record, is checked against the hash of
its values in the table, which the reader computes from the bytes of the section: it does not
read the values. Compaction checks each section as `everygraph verify` does, its BLAKE3 hash too.

**No amplification.** The table's hash and the values say that the bytes are those that
were written, not that who wrote them followed this text. No field of a header block or
of the TOC may make a reader allocate or read more than a bound linear in the bytes the
field refers to, and every bound is checked before the allocation or the read: the
header read is fixed (4,224 bytes); the TOC is read only once a valid header points to
it and is at most 16 MiB; entries and names are counted against the TOC's own length
(§ 4), so what a reader holds after opening is linear in the TOC; a provenance record is at
most 64 KiB and at most its section; sections are hashed and copied in bounded pieces,
never read whole for the container's sake; the values of its blocks are held only for a
section that lies inside the file, 1/32,768 of it (§ 3.1); and no pointer is followed
from a section to another section, so nothing is read twice or recursively.

## 8. Updating

Sections are added to a file, never changed in place. A writer works on one file at a
time, with no other writer on it (§ 11), and its storage offers positional writes, a
length, and a **sync** after which everything written before it survives a crash of the
machine (in Rust, `everygraph_core::ByteSink`; on a native file, `fsync`).

**Appending.** The **committed end** of a file is the padded end of the TOC of its
newest valid commit. Sections are written from the committed end on, one after
another, each followed by its values (§ 3.1) and explicit zero padding (the bytes there may be
left over from an earlier write that was never committed, so they are written, not assumed). Nothing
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
acknowledged and the writer is **poisoned**: it does nothing more, and the file must be opened
again to go on. Before that, it cuts the file to the length that it had before what is not
committed (after its last commit, or when it was opened), which frees the disk that a commit
filled. It does not cut once the commit has begun step 3, since that commit may then be the
file's state; when it fails there, the bytes stay past the committed end, where § 7 allows them.
The cut fails on Windows while a process, the writer's own among them, maps the file: the next
commit writes over those bytes.

A sync that returned an error is never retried and then trusted. After a failed `fsync`,
Linux may mark the dirty pages that it could not write as clean, report success on the
next call, and keep serving from the page cache bytes that never reached the disk
(Rebello et al., *Can Applications Recover from fsync Failures?*, USENIX ATC 2020). So
to open the file again is not to read what is on the disk. The protocol is safe anyway:
a commit writes again, whole, every byte after the committed end that it relies on
(sections, their values, padding, TOC and its padding, header block), and relies on
bytes before the committed end only through syncs that succeeded. What the page cache
holds of a failed commit is past the committed end of the commit that the file reads as,
and the next writer writes over it.

When `g` is 2^64 − 1 there is no next generation: the writer refuses to commit and writes
nothing. Generations never wrap. The rule exists so that a damaged or hostile header cannot make
a commit look successful.

**After a fallback.** A file opened at an older commit (§ 7: the newest TOC unusable, or
a header block unreadable) is not updated unless the caller asks for it explicitly
(`Writer::update_recovered`): its committed end is the older commit's, so the first
commit writes over the newer commit's sections and TOC, and step 3 over the header
block that may have held it. That newer commit may be intact but for one bad sector; a
writer must not destroy the only copy without being told to.

A new file is created the same way: length set to 0, then to 8192 (two zero header
blocks), sections, then steps 1–4. It is written under a temporary name
(`NAME.eg.partial`, ADR 0027) and renamed to `NAME.eg` only after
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
- A reader that opens the file between steps 1 and 4 reads the previous commit, whole. The table
  of step 1 is then past its end, as after a crash: the lock of the writer tells the two apart
  (§ 7).
- What remains of an interrupted write is bytes past the committed end, which no commit
  refers to; the next writer writes over them and step 1 cuts off any excess.
- After step 4 returns, the new commit survives any crash.

Removing a section is a commit whose TOC no longer lists it; its bytes stay until
compaction. Replacing a section is a removal and an addition under the same name. A
writer may commit several times in one session: each commit is a generation, and a crash leaves
the file at the last one that reached the disk.

`crates/everygraph-format/tests/all/container.rs` tests these guarantees at every step of a
commit. A sink records every write, length change and sync, and the test checks every image that
this model of a sync allows: each write lost, torn, replaced by garbage or out of order, a
second update from a crashed image, and a commit to a file opened at an older commit. The model
is argued, not measured on hardware. `crates/everygraph-io/tests/all/container.rs` kills a real
process while it writes, which tests the death of a process only: the page cache survives it.

**A lost write.** A disk that acknowledges a sync and still loses a write before it is outside
this model. The reader detects most such losses: a lost table of contents fails its hash and the
reader falls back (§ 7), and a lost part of a section fails the check of its blocks at the first
read. If the header block of the newest commit is lost after step 4 returned, the other block
still holds the previous commit, whole, and the file opens as that commit with no error.
Verification finds the table of the lost commit (§ 7) and says so, until the next commit writes
over it. A crash after step 1 and before step 3 leaves the same file, and verification says the same.
`crates/everygraph-format/tests/all/faults.rs` loses each write of a
run in turn.

## 9. Compaction

Compaction writes a new file holding exactly the sections of the newest commit (same
names, kinds, codecs, hashes and provenance references; provenance records first, then
in the order of the original offsets), as one commit of generation 1. Every section is
checked against its hash, and its values against theirs, while they are copied, in one
pass: a damaged section stops the compaction, which never makes damage look whole. The
new file is written under a temporary name and persisted over the original (§ 8); the
original is not modified, so a crash during compaction leaves it as it was.

What compaction reclaims is the file's length minus the bytes the newest commit uses
(the header blocks, every section and the TOC, each with its padding): sections removed
or replaced, older TOCs, and bytes of writes never committed. Those can be all that is left of a
newest commit that was lost (§ 7), so `everygraph compact` refuses such a file unless it is asked
to go on. A reader can compute it
from the TOC alone (`Container::reclaimable_bytes`).

## 10. Versions

- **The number of the format.** Until the freeze (#273) the major version is 0 and the minor
  version is the number of the format, written `0.2`. It goes up by one with each change after
  which a writer would not write the same file for the same input: another layout, codec, name,
  parameter, or value of a hash. The change of a file that a person can still read is one too,
  because nothing says which of the two states wrote it.
- **One number is read.** A reader refuses every other number, earlier or later, in either header
  block whose hash matches (§ 2, § 7), with the two numbers and the way: build the file again from
  its data. No code reads what an earlier number wrote. The rule that lets a reader skip what a
  later minor version adds comes with the freeze.
- **1.0 is an earlier format.** Every file from before the first number says 1.0, whatever its
  state. A reader calls it an earlier one, and the freeze takes another number.
- **The block hash stays in every version:** bytes 96–127 of a header block are the
  unkeyed BLAKE3 hash, 32 bytes, of bytes 0–95. A reader recognizes a newer block only through
  that hash; without it, it would read the block as torn, and a writer could overwrite the newer
  commit. A later version may add header fields after byte 128 under a hash of its own.
- **Required features.** A bit set in the header: a reader refuses a file in which a bit that it
  does not know is set, without falling back to an older commit. A bit is for what must be
  understood, such as a section kind without which the graph would read wrong. None is defined.
  Bit 0, `segments`, is reserved (§ 13), and a reader refuses a file that sets it. The bit goes
  with kind 6: a file holds the segment manifest exactly when it sets bit 0.
- **Optional features.** A bit set that a reader may ignore; writers keep the bits that they find.
  None is defined.
- **Unknown kinds** are listed and skipped (§ 5). **Unknown codecs** make a section unreadable
  but not unverifiable (§ 5).

## 11. Memory maps and concurrent use

A writer only ever writes the header block of step 3 and bytes at or after the
committed end, and only ever shortens the file to the TOC's padded end or, after a
failure, to its length of before (§ 8), each at or after the committed end of every
earlier commit. So for a reader of any earlier commit, the bytes from 8192 to that
commit's committed end never change while it reads.

That is what makes reading during an update safe, under one rule: a reader that maps a graph
file maps only the range from 8192 to the committed end of the commit that it opened
(`Container::stable_range`, `everygraph_io::MmapSource::from_file_range`), and keeps the header
and the table that it read before mapping (`Container::with_source`). To read the header blocks
again could find a newer commit, whose sections are past the map. A map of the whole file is not
safe against a commit by someone else: step 3 changes 128 bytes that it covers, and step 1 may
cut off an uncommitted tail that it covers, and a touch of those pages then ends the reader with
`SIGBUS`.

Within one process, `everygraph_io::FileSink` refuses each write or length change that would
reach a mapped range (`ResourceBusy`): a commit goes through beside a map of that range, and on
Unix fails beside a whole-file map (on Windows there is no such guard). A map reads the file's
length and registers its range in one step, so no sink of the process can shorten the file
between the two. Windows refuses to shorten a file that another process maps: there step 1
leaves the bytes past the new committed end in place, which § 7 allows and a later commit or
`compact` removes. An older table can be among them, and § 7 says how a reader knows it.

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

A reader takes no lock to read. It asks for the lock only when it found what a lost commit leaves
(§ 7, `everygraph_io::nobody_writes`): it takes it shared and gives it back at once (on Windows, it
opens the file with the share mode of a writer). A writer that opens the file in that moment is
refused as beside another writer.

**A map is safe under one invariant:** Everygraph maps only files that it wrote, and no writer,
of this process or another, changes the mapped bytes or cuts the file into them. To break it is
undefined behaviour, or ends the process with `SIGBUS`. The rules above keep it inside a process
and between two processes of Everygraph; nothing keeps it against another program. An error of
the disk under a map also ends the process, where a positional read returns the error.

## 12. Decided here

- **Two header blocks, alternated**, not one header rewritten in place: a power cut could tear a
  single block, and with it the only pointer to the TOC. Each block has its own 4 KiB page, so a
  drive that rewrites a whole 4 KiB sector to change 128 bytes cannot damage the other.
- **A header block counts only when its own hash matches**, and the version check runs on such a
  block. Otherwise two crashes in a row can make a file unreadable while an older commit is
  intact. ZFS chooses its uberblock, and btrfs its superblock copy, by the same rule.
- **The TOC is the last committed item**, so the committed end follows from the header alone and a
  writer never searches for free space.
- **Bytes are checked at their first read, not on open.** To open a file reads its header and its
  TOC, whatever its size, and a run pays for the blocks that it reads and no others (§ 7).
- **Blocks of 4 KiB with XXH3-64 values, in two levels** (ADR 0004). A reader that wants one list
  reads the page of the drive that it is in and no more. The values of the blocks are 1/512 of
  the file, too much to hold for a reader within a small budget, so it holds the values of their
  pages. BLAKE3 stays the hash of a whole section: other programs have it, and the identity of a
  column and the parts of a result are named by it.
- **Fall back to the older commit** when the newest TOC cannot be used, read errors included,
  and say so: a bad sector then costs the last commit, not the graph. Writers do not follow a
  fallback without consent (§ 8), so to read the older commit never destroys the newer one.
- **Names sorted in the TOC**: look-up by binary search, and uniqueness checked in one pass,
  with no hash table in the format.
- **The name area is the names concatenated, nothing else**: a TOC of 16 MiB holds at most 16
  MiB of names. Names that may overlap could hold many times that.
- **Provenance records are sections** referred to by entry index, not fields of each entry: one
  record serves many sections, and records are hashed as everything else. A record refers to no
  record, so a copy can write every record first.
- **Provenance in a fixed binary layout**, not JSON: a reader in any language parses it with
  length-prefixed reads, and the format crate needs no JSON library.
- **BLAKE3 from the `blake3` crate with its `pure` feature**: no C or assembly to build on any
  target. It is on the path of writing sections and of `verify`, not of reading.
- **Results are found by name, then checked against their record.** The name holds a hash of the
  key, so a look-up is one binary search in the TOC and one record read, however many results
  the file holds.
- **A result of many arrays is one result with parts**, not many results: one key, one record
  and one look-up find all of it, and to replace it cannot leave a stale array. The adjacencies
  of parts have kinds of their own (11 to 13), so that no reader takes one for the graph's.
- **The graph identity is a digest of the logical graph, computed at build** (§ 6), not a hash
  of the encoded sections. Another encoding, `compact` or an added column then keeps every
  stored result and every map's `source.graph` (`egmap.md` § 2.2). Iceberg and Delta make the
  same choice: a compaction is marked as not changing data. Readers take the digest from the
  record, so to open a file and to look up a result read no list.
- **Columns are outside the identity, each with a digest that results name as inputs** (§ 6,
  "Lineage"), so a changed column makes stale only the results that read it.
- **Results are stored as Arrow columns** with a descriptor and a null rule (§ 6, ADR 0033): one
  column encoding has one reader, one fuzz target and one checker, and Arrow tools read results
  without Everygraph.
- **The cache key holds the algorithm's version, not the engine's.** An upgrade that does not
  change an algorithm keeps its stored results; one that does changes the version, and so the
  key.
- **`MmapSource` has a safe constructor**, under the invariant of § 11. This is the custom of the
  Rust ecosystem for data files that are only read. An unsafe one would bring `unsafe` into the
  kernels, which the project forbids.
- **One writer at a time is a lock that refuses, not one that waits.** On Windows it is the
  share mode of the writer's open (no other handle may write), not `File::try_lock`: that is a
  mandatory lock there, under which readers in other processes could not read the file either.

## 13. Segments (reserved, not built)

Segments let a file grow by appends (#111, ADR 0028). No writer writes one and every reader
refuses a file that holds one. This section fixes only what later appends need, so that they
arrive without another meaning for what exists.

**The signs in the file.** Required bit 0 of the header is set exactly when the file holds the
segment manifest: its graph is the union of more than one run of edges, or was before a merge. A
segment's sections are named `seg/`, the segment number as 8 lowercase hexadecimal digits, `/`,
and the name that the section would have in a file without segments
(`seg/0000002a/adjacency.out.index`); the base run keeps the plain names. The manifest is one
section of kind 6, named `segments`. Its byte layout, the merge policy and the rules of reading
come with #111.

**What a segmented file holds:** a base run and segments `1 … k`, each a complete set of graph
sections (adjacency out and in, `.events`, columns, dictionary extension) over the node ids
`0 … n_i − 1` known after it. The manifest lists, for each segment: its number, its level
(compaction tier), the node count after it `n_i`, its pairs, its events, `t_min` and `t_max` of
its events in the time column's unit (absent without a time column), the input fingerprints, and
the hashes of its sections. The graph of the file is the union of the events of all runs. An
append writes one segment and commits. A merge writes a merged run and commits a TOC without the
runs that it replaces; a reader of an earlier commit keeps reading those (§ 11), and `compact`
reclaims their bytes.

**The adjacency of a segment** may set the index flag `sparse` (`eg-adjacency.md` § 3, bit 0).
Its lines then cover only the nodes that have a list: line `l` holds those of ranks
`48·l … 48·l + 47`. An Elias–Fano sequence (`eg-adjacency.md` § 2) of these nodes comes after
the table, and the 8 bytes at 48 hold their number. The differences still count from the node.

**The identity is a chain over the batches.** `id_0` is the identity of the base run's graph,
computed as § 6 says and recorded in the manifest when the first segment is appended. After the
append of batch `k` the identity is `id_k = BLAKE3(id_{k−1} ‖ digest_k)`, the two values as 32
bytes each. `digest_k` is the **batch digest**: the identity, by the rule of § 6, of the lists
that batch `k`'s run holds, as the append first wrote them, with `n` the node count `n_k` after
the batch and the directedness of the file. That is the rule for a batch that only adds events.
The digest of a batch that retracts events covers apart the events that it adds and the events
that it retracts, each of these by its edge id, under a tag of its own in place of
`"EGGRAPH\0"`; its bytes, and the digest of a column whose values are in several runs, come with
#111. The manifest records each batch digest at the append. It is never computed again, and
every merge and compaction copies it, so they never change the identity: a file whose runs were
all merged keeps its manifest, required bit 0 and `id_k`. `verify` checks a merged run byte for
byte against the runs that it replaced; that check, not the identity, protects stored results
against a faulty merge. A result keyed by `id_j`, with `j < k`, is a result about a prefix of
the current graph, never served for the new one.

**Order and ids.**

- Graph order is the base's order, then the new identifiers of each segment, in the order in
  which its input first names them. This holds also when the base has the order `sorted-key`: a
  new identifier goes after every node of the runs before, whatever its value.
- A node or edge id names the same node or edge through appends, merges and compaction. A node
  whose events were all retracted keeps its id.
- The edge id of an event is its run's first edge id plus its position in the input order of its
  batch. Merges and compaction copy it, and a retracted event leaves a gap. The edge-id column
  is `uint64` in every run, so that 2^32 events or more never change its type.

**Aggregates and statistics.**

- A pair's aggregates cover its events in every run. The newest run that touches a pair stores
  them, computed again from exact stored values, and they replace the older ones.
- A graph read with `duplicates="sum"` and a floating-point weight cannot be appended to
  (`Unsupported`, exit status 2): its rows are gone, and rounded sums do not add up exactly.
- The stored type of a pair sum is fixed when the file is built. An append that would make a pair
  sum overflow it is refused with `Unsupported` (2), naming the column, and the file is left
  unchanged. The way forward is a new file built from all the batches.
- Column statistics are recorded for each run and for the whole graph. An append updates those
  of the whole graph exactly, from what its run adds, and scans no older run, but in the one
  case that is named below.
  - `count`, `null_count` and `nan_count`, and the `min` and `max` of a per-event column, are
    combined from the values of the run.
  - `sum`: each run records its exact accumulator, not its rounding to `float64`. The sum of the
    whole graph is the exact sum of the accumulators, rounded once.
  - Under `"sum"`, where a run replaces the stored value of a pair, its `count` covers only the
    pairs that it adds, and its accumulator holds the difference from the values that it
    replaces. So nothing is counted twice. With 5 in the base and a row of 8 appended to the
    same pair, the run stores 13, its `count` is 0 and its accumulator holds 8: the whole graph
    has one value, and its sum is 13.
  - Under `"sum"`, `min` and `max` are updated from the values that the append writes. When a
    value that it replaces was the recorded `min` or `max`, both are computed again at that
    commit, by one pass over the per-pair columns of every run, not over the events. A merge
    always computes them again.
  - The largest multiplicity is the larger of the recorded one and those, over all runs, of the
    pairs that the run touches. A pair that is in several runs can have a multiplicity that no
    single run has.
- Results depend on the batches of the file, never on how its runs are merged or compacted.
