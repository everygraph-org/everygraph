# Compressed adjacency: byte layout, version 1

Status: specification for 0.1, written by #30 (adjacency codec);
the `.stats` section (§ 3.3) by #422 (graph stats), its version 2
(the size of the in-lists) by #424 (planner v2).
**Revision 2, 2026-11-25 (ADR 0028):** an adjacency stores pairs, and the events of a pair
are found through a third byte string, the `.events` section (§ 3.1), announced by index
flag bit 1 (§ 3); flag bit 0 is reserved (§ 3); the block rule no longer fixes the order of
reductions (§ 4); merged runs are byte-identical to encoded ones (§ 4). For a graph without
repeated pairs the index and the data are byte for byte those of revision 1; their version
field stays 1 (§ 6). Implemented by
`crates/everygraph-format/src/adjacency/` (the `.events` section by #35; the in-adjacency of
§ 3.2 by #38, in `crates/everygraph-ingest/src/build/transpose.rs`). The decision it
implements is DESIGN D4 with the conditions of ADR 0004; the measurements behind it are
FINDINGS § C and § M1-13 and the pull request of #30.

An **adjacency** is `n` sorted lists of `u32` (the neighbours of nodes `0 … n − 1`). It is
stored as two byte strings, the **index** and the **data**, and, when some pair of the
graph has more than one event, a third, the **events** (§ 3.1). The `.eg` container (#28)
keeps each as a section; nothing in them refers to the container, and each can be read
from any positional byte source. All integers are little-endian.

Contents: 1 Records (the data) · 2 Elias–Fano sequences · 3 The index (3.1 Pairs and
events, 3.2 The in-adjacency, 3.3 Statistics) · 4 Blocks · 5 What a reader checks ·
6 Versions · 7 Sizes measured · 8 Decided here.

---

## 1. Records (the data)

The data is the concatenation, in node order, of one **record** per node whose list is
not empty. A node with an empty list has no record. Nothing precedes, separates or
follows the records.

The list of node `v` with `d ≥ 1` neighbours `x_0 < x_1 < … < x_{d−1}` (strictly
increasing `u32`: each neighbour once, because an adjacency stores pairs, § 3.1) becomes
`d` **words**, in 32-bit wrapping arithmetic:

- `w_0 = zigzag32(x_0 − v)`, where the difference is taken modulo 2^32 and read as a
  signed 32-bit integer `t`, and `zigzag32(t) = (t << 1) xor (t >> 31)` (arithmetic
  shift). So `x_0 = v + unzigzag32(w_0) mod 2^32` with `unzigzag32(w) = (w >> 1) xor
  −(w and 1)`.
- `w_j = x_j − x_{j−1} − 1` for `j ≥ 1` (no wrap: the list increases).

The words are coded with **Stream VByte** (Lemire, Kurz and Rupp, 2018):

```
record = control[0 .. ⌈d/4⌉)  data bytes
control[i] bits 2k, 2k+1  = (byte length of word 4i + k) − 1,  k = 0..3
word j: its byte length L_j ∈ {1, 2, 3, 4} is the fewest bytes that hold it;
        its L_j low bytes, least significant first, follow the words before it
```

The data bytes of word `j` start after all control bytes and after the data bytes of
words `0 … j − 1`. In the last control byte, the fields of words `≥ d` are **written as
zero and ignored by readers**. The record's length is `⌈d/4⌉ + Σ L_j`.

Example: node 5 lists 3, 4, 300. Words: `zigzag32(3 − 5) = 3`, `4 − 3 − 1 = 0`,
`300 − 4 − 1 = 295`. Lengths 1, 1, 2 → control byte `0b00_01_00_00` = `0x10`. Record:
`10 03 00 27 01` (5 bytes).

For any list whose first neighbour is within 2^31 − 1 of `v`, `w_0` equals the 64-bit
zigzag of `x_0 − v`, so the records are byte-identical to the Stream VByte records of the
lab (lab C's `svb` codec and `79446ebc88b2:lab/m1-13-compressed/src/store.rs`), without the lab's
degree prefix (§ 8).

## 2. Elias–Fano sequences

A non-decreasing sequence of `len ≥ 1` values `y_0 ≤ … ≤ y_{len−1} ≤ U` (the
**universe**) is stored with `l` low bits per value:

- `l = ⌊log2(⌊U / len⌋)⌋` when `⌊U / len⌋ ≥ 2`, else `l = 0`. It is not stored.
- **Low part:** `y_i mod 2^l` at bit positions `i·l … i·l + l − 1` of a bit string, bit
  `p` being bit `p mod 64` of 64-bit word `⌊p/64⌋`; stored as `⌈len·l / 64⌉` words
  (`u64`, little-endian).
- **High part:** a bit string of `len + (U >> l)` bits in which bit `(y_i >> l) + i` is
  set for every `i` and no other bit is; stored as `⌈(len + (U >> l)) / 64⌉` words.
- Every bit past the end of either string, in its last word, is zero.

`y_i = ((select_1(i) − i) << l) | low_i`, where `select_1(i)` is the position of the
`i`-th set bit (from 0) of the high part. A reader may keep select samples in memory;
they are not part of the format.

## 3. The index

```
offset  size  field
0       8     magic          "EGADJIDX"
8       4     version        1
12      4     flags          bit 1 `events` (§ 3.1); bit 0 reserved (below); every
                             other bit 0
16      8     nodes          n, at most 2^32 − 1
24      8     entries        Σ d_v
32      8     data_bytes     length of the data
40      8     blocks         b: 0 if n = 0, else 1 ≤ b ≤ n
48            block starts   b + 1 × u32: first node of each block, then n;
                             zero bytes up to a multiple of 8
              block codecs   b × u8: 0 for every block (§ 4); zero bytes up to a
                             multiple of 8
              byte offsets   Elias–Fano, len = n + 1, U = data_bytes: the offset in
                             the data of the record of each node (of the next record
                             for an empty list), then data_bytes
              entry offsets  Elias–Fano, len = n + 1, U = entries: Σ_{u<v} d_u for
                             each v, then entries
```

The low part of each sequence is followed directly by its high part; the entry offsets
follow the byte offsets directly. The index has no other content: its length is
determined by the header, and must be exactly that.

The degree of `v` is `entry[v + 1] − entry[v]` (distinct neighbours: the number of
pairs); its record is `data[byte[v] .. byte[v + 1])`. The entry offset of `v` also indexes
the per-pair edge columns (§ 3.1, #37).

**Flag bit 1, `events`,** is set exactly when the adjacency has a `.events` section
(§ 3.1). It makes the presence of the section part of the index, so that a lost section is
an error and not another valid graph, and it is the signal that a reader must understand
the section: a reader of revision 1 refuses the bit, as it refuses every flag (§ 6).

**Flag bit 0, `sparse`, is reserved for segments** (ADR 0028; issue #111): the index then
holds, after the block codecs, an Elias–Fano sequence of the node ids that have a list
(`len = present`, `U = nodes`), and the offset sequences run over present nodes only, so
that a small segment of a large graph does not carry a dense index of about `2(n + 1)`
bits. Its header fields are specified with segments; until then no writer sets the bit,
and a reader refuses it as it refuses every flag (§ 6).

### 3.1 Pairs and events

An adjacency stores **pairs**: the list of `v` holds each neighbour once, whatever the
number of events (input rows stored as edges, `docs/spec/graph-semantics.md` § 1) of the
pair, in increasing internal id of the neighbour (§ 1) — which is graph order until a
renumbering (#34, #179). When the graph
has more than one event for some pair, the index sets flag bit 1 and the section
`<name>.events`
(container kind 5, or 13 for the adjacency of a result part, `eg-container.md` § 6;
`<name>` is the adjacency's name, so `adjacency.out.events` beside
`adjacency.out.index` and `adjacency.out.data`) holds, for each entry in entry order, the
number of events of the entries before it, then `events`:

```
offset  size  field
0       8     magic          "EGADJEVT"
8       4     version        1
12      4     flags          0 (no flag is defined in version 1)
16      8     entries        the entries of the adjacency's index
24      8     events         Σ over entries of the events of each; events ≥ entries
32            event offsets  Elias–Fano, len = entries + 1, U = events: ev[e] for
                             each entry e, then events
```

The low part is followed directly by the high part; the section has no other content,
and its length is determined by the header and must be exactly that. Entry `e` has
`ev[e + 1] − ev[e] ≥ 1` **stored events**, at the **event offsets** `ev[e] … ev[e + 1] − 1`,
in the storage order of `docs/spec/graph-semantics.md` § 2.5. **Per-event columns** (a
time, the weight of each row under `duplicates="events"`, the edge id that reaches a wide
or cold column, DESIGN D9) are indexed by event offset; **per-pair columns** (aggregates
over a pair's events, the `edges` column of `duplicates="sum"`) by entry offset.

A graph whose every pair has one stored event — any graph read with
`duplicates="collapse"` or `"sum"`, and any input without a repeated pair — has **no
`.events` section** and flag bit 1 clear: its event offsets are its entry offsets, and a
per-event column is then also a per-pair one. A writer never writes a `.events` section
in which every entry has one event. The number of stored events is the multiplicity of
the pair (`graph-semantics.md` § 1) except under `"sum"`, where the multiplicity is the
`edges` column (`graph-semantics.md` § 2.4); a reader of this format alone cannot tell
the two apart, and the graph layer must.

`events` counts the events *of this adjacency*: on an undirected graph each event of a
pair `{u, v}` with `u ≠ v` lies in the ranges of both entries (in the list of `u` and in
that of `v`), in the same order, so `events` of the out-adjacency is `2·num_edges` minus
the events of kept loops. Each adjacency of a graph (out, and in on a directed graph,
ADR 0006) has its own `.events` section when it has repeated pairs, and its own event
offsets.

### 3.2 The in-adjacency

A directed graph also stores its **in-adjacency** (DESIGN D6, ADR 0006): the adjacency
named `adjacency.in` (sections `adjacency.in.index`, `adjacency.in.data` and, when the
out-adjacency has one, `adjacency.in.events`), in the format of this document. The list of
`v` holds, in increasing order, every `u` whose out-list holds `v`; a kept loop is the
entry `v` in both lists of `v`. Each entry has the stored events of the same pair, in the
same order, so its `.events` section exists exactly when the out-adjacency's does, with
the same `events` (§ 5). It is a function of the out-adjacency alone: the build writes it
unless asked not to, and it can be added to a file later, by an update of the container;
the bytes are the same either way. It does not enter the graph identity
(`docs/spec/eg-container.md` § 6): adding it keeps the identity and the results stored
before. An undirected graph has no in-adjacency.

### 3.3 Statistics

Each adjacency of a graph may have a **`.stats` section**: `<name>.stats` (container kind
14, `eg-container.md` § 5), beside `<name>.index`. It holds counts of the lists that a
planner, `explain` and the graph profile read without a pass over the lists. The build
writes one for each adjacency it writes (out, and in on a directed graph), counted in
the pass that writes the index; it is a function of the index and the data alone. The
section is optional: a reader that finds none takes the counts that the index gives from
one pass over the index (every field but `loops`, `gap_bits` and the in-lists), and goes
without the others: they are not known, never 0. It does not enter the graph identity
(`eg-container.md` § 6), and `compact` copies it as any section.

```
offset  size     field
0       8        magic          "EGADJSTA"
8       4        version        1
12      4        flags          0 (no flag is defined in version 1)
16      32       sections       the binding to the index and data (below)
48      8        nodes          the index's nodes
56      8        entries        the index's entries
64      8        max_degree     the longest list
72      8        loops          entries of a node in its own list
80      8        gap_bits       the log-gap bits (below)
88      8        hubs           lists with d · nodes > entries: longer than the mean
96      8        hub_lines      lines (below) that hold at least one hub
104     4        range_shift    s: a range holds 2^s nodes (below)
108     4        reserved       0
112     33 × 8   lists          lists per degree bucket k, k = 0 … 32
376     33 × 8   bucket_entries entries of those lists, per bucket
640     r × 8    range_entries  entries of the lists of each range, in node order
                 (version 2 only:)
640+8r  8        in_max_degree  the longest in-list (below)
648+8r  8        in_data_bytes  the bytes of the in-lists' data part (below)
```

- **Binding.** `sections` is BLAKE3 of the 32-byte hashes, in the table of contents, of
  `<name>.index` and `<name>.data`, in this order: the sections the counts were counted
  from. A record does not vouch for an index or data written after it (as the graph
  identity's `graph.sections`, `eg-container.md` § 6). A writer that replaces the index
  or the data writes the record again or removes it.
- **Degree buckets.** Bucket 0 holds the empty lists; bucket `k ≥ 1` the lists of
  `2^(k−1)` to `2^k − 1` entries. The lists and entries of at least `2^j` entries are
  the sums over the buckets above `j`.
- **Ranges.** `s` is the smallest integer with `⌈nodes / 2^s⌉ ≤ 1024`. Range `i` holds the
  nodes `i·2^s … min((i + 1)·2^s, nodes) − 1`; there are `r = ⌈nodes / 2^s⌉` ranges, none
  for a graph of no node. The sums over ranges of a larger power of two follow.
- **Log-gap bits.** For each entry, its gap `g`: `|x_0 − v|` for the first neighbour of
  `v`, `x_j − x_{j−1}` for each later one; then `⌊log2 g⌋ + 1` bits, and 0 bits for
  `g = 0`. `gap_bits` is their sum over all entries.
- **In-lists.** The in-lists of an adjacency are its transpose: the list of `t` holds
  each `v` whose list holds `t`. `in_max_degree` is the longest of them and
  `in_data_bytes` the length of their data part as § 1 encodes it, `Σ_t (⌈d_t/4⌉ + the
  bytes of its words)`. For the out-adjacency of a directed graph they are the
  in-adjacency's (§ 3.2), whether the file holds it or not; for an in-adjacency they are
  the out-adjacency's; for an undirected graph they are its own lists. A writer that has
  not counted them writes version 1.
- **Unchecked counts.** A planner reads `max_degree` and the in-lists as a record gives
  them, checked only by the rules of § 5, so a record can say less than the lists hold.
  The run sizes every buffer from the index and the lists it reads, under the memory
  budget's ledger: a record that lies low turns a plan that fits into a typed refusal
  during the run, never into more memory than the budget.
- **Lines.** Line `i` holds the nodes `16·i … 16·i + 15`. Sixteen nodes is a fixed
  resolution of id locality, not the size of a cache line: a reader that needs the count
  at another width (8-byte values, 128-byte lines) counts it from the index. At this
  resolution, the packing factor of Balaji and Lucia (IISWC 2018, Algorithm 2) is
  `hub_lines / ⌈hubs / 16⌉`.

A version-1 record is `640 + 8r` bytes, at most 8,832; a version-2 record is `656 + 8r`
bytes, at most 8,848. A reader of version 2 reads both: a version-1 record has every
field but the in-lists, which are then not known.

**A reader uses a record only when it can trust all of it, and otherwise reads the
section as absent** (the section is optional, and its degree counts come again from the
index): a record of a version or flags it does not know, a record longer than its
version gives, and a record whose `sections` is not the binding of the file's index and
data are ignored, never an error. Later counts may be appended to the record within this
kind, under a new version; a reader ignores the fields beyond what it knows by ignoring
the record. A record of version 1 or 2 shorter than its length, or whose counts break a
rule of § 5, is an error.

Each field names its reader (a field without one is not written):

| Field | Reader |
|---|---|
| `nodes`, `entries` | they bind the record to its index; their ratio, the entries per node, chooses a flat index (#337) |
| `max_degree` | the registry's memory formulas: a reader's longest batch, a merge task, the long lists of a wave (#418, #424) |
| `lists`, `bucket_entries` | the graph profile's degree histogram (#183); the registry's formulas over the lists and entries above a degree (#444, #316); hub residency |
| `loops` | the graph profile; `verify` against the provenance `self_loops` |
| `gap_bits`, `hubs`, `hub_lines` | the choice to offer a reorder, and its line in `explain` (#179) |
| `range_entries` | partition-centric layouts (#22) |
| `in_max_degree`, `in_data_bytes` | the planner's bound of the in-lists a directed file does not hold, which a call builds: their readers and the bytes they hold (#424) |

Not stored, because the file already holds them: the bytes of each section (the table of
contents), the bytes of each block (the byte offsets at the block starts, § 3), the
events and the largest number of events of an entry (§ 3.1, and the provenance parameter
`multiplicity.max`, `eg-container.md` § 6). Counts that depend on results (the largest
component, the levels of a BFS or a k-core) are not counts of the build: they come from
stored results (`everygraph_engine::hints`).

## 4. Blocks

Blocks are node-aligned runs of lists: block `i` holds the lists of nodes
`start[i] … start[i+1] − 1`. Blocks are the unit of I/O and of encoding. The order of
result-bearing reductions is not taken from them: it is fixed by reduction blocks of node
ranges that are a function of the graph, never of the file's blocks, the scan's chunk
size, the thread count, the memory budget or the storage format (raw or compressed) — the
reduction blocks of the edge-map framework (#44) and of PageRank (#47). So re-encoding,
merging segments or compacting never changes a result (DESIGN D14).

The codec byte of a block says how its records are coded. Version 1 defines only 0, the
records of § 1; a reader refuses any other value. (The issue reserves the field for an
archival block coding, varint + zstd, measured at 2.4 bits per entry on a web graph in
FINDINGS § C; it is not specified yet.)

An encoder is a deterministic function of its input. The codec byte it writes for a block,
and every parameter of that codec, depend only on the lists of the block and on the
encoder's fixed settings, never on random sampling, timing, the thread count or the memory
budget. Equal input therefore gives equal bytes (DESIGN D7, D14). Adaptive formats that
choose an encoding by sampling with a random generator, as BtrBlocks does
(`docs/research/sota-ingest-query.md` § 3), are excluded; any sampling a future codec needs
is seeded by position.

Any valid directory may be written. The encoder of `everygraph-format` writes blocks
greedily: a block closes before a list that would take it past 65,536 entries, or when it
holds 65,536 nodes; a list longer than 65,536 entries therefore has a block of its own,
and no list is ever split.

**No restart points inside a list** (#174, `9f0476a5d069:lab/m1-17-chunked-hub-records/README.md`).
A record is decoded from its start; version 1 has no chunk directory. A reader splits
the work on a long list in other ways: prefix decode stops near the entry a body needs,
and a list decoded once can be handed out in parts. The decision rests on these
exploratory counts and interleaved times (16 threads unless said):

- The decode surplus of compressed BFS is 1.47–2.04× the entries examined on orkut,
  twitter-sym and Friendster, and 1.67–1.76× for components. None of it is whole-block
  decode; all of it is the overshoot of prefix decode's pieces. Long lists decoded by
  one task cost 1.00–1.08× in a span model of BFS and components on eight graphs of
  four families (1.24× on the smallest, rmat-20-a570).
- Chunks of 256, 1,024 or 4,096 entries, each decodable alone, gave no gain on BFS,
  3-hop, k-core, `PageRank` or the forward lists of triangle counting (twitter-sym,
  sk-2005, Friendster; 16 and 1 threads); chunks of 256 made `PageRank` and the forward
  lists slower on twitter-sym.
- Chunks gain when one query reads one hub (twitter-sym, sk-2005): its whole list in
  0.42–0.54× the time (the chunks decode in parallel), common neighbours with a small
  node in 0.001–0.003× (a few chunks instead of the whole list). Hub lists above 1,024
  entries held raw in memory beside the adjacency need no format change and give
  0.28–0.29× and 0.001–0.005× (0.0047 against 0.0035 with chunks for common neighbours
  on twitter-sym), but they cost memory: 4.0 GB on twitter-sym and 5.5 GB on sk-2005,
  against 1.6 and 1.7 GB of compressed hub records. Restart offsets would cost 0.011
  bits per entry at 1,024 entries per chunk.

The case left, an intersection against a hub that is not held raw (out of memory, or a
budget too small for the raw lists), can be served later by a new block codec value
with a chunk directory (§ 6). A version-1 reader refuses any non-zero codec byte when
it opens the index (`UnsupportedBlockCodec`), so one chunked block makes the whole
adjacency unreadable to it.

**A merged run is byte-identical to the run an encoder writes for the same pairs** (and
the same events): records, Elias–Fano sequences, the `.events` section and the greedy
block rule are pure functions of the lists and their multiplicities. Every writer of
Everygraph — the in-memory encoder of #30, the streaming encoder of #35, a merge of
segments (#111) — follows the greedy rule, so "compacted" and "built in one ingest" are
the same bytes for the same history, and a merge can be checked by re-encoding.

## 5. What a reader checks

Opening (the index): the magic, version and flags; `nodes < 2^32`; the block count against
`nodes`; the exact length; strictly increasing block starts from 0 to `nodes`; codec bytes
and every padding byte or bit zero; the number of set bits of each high part; both
sequences start at 0 and end at their universe; for every node, offsets that do not
decrease, a degree below 2^32, and a record length `r` that fits the degree `d`: `r = 0`
when `d = 0`, else `⌈d/4⌉ + d ≤ r ≤ ⌈d/4⌉ + 4d`. Then the data length must equal
`data_bytes`.

The events, when flag bit 1 is set (a `.events` section without the flag, and the flag
without a `.events` section, are errors). On opening: the magic, version and flags; `entries` equal to the index's;
`events > entries` (a section in which every entry has one event is refused, so that a
graph has one stored form); the exact length, computed with checked arithmetic (`events`
is any `u64` and `l` can reach 63, so `len·l` and `U >> l` are computed in 128 bits or
refused on overflow). At the first use of the section, before any value read from it is
returned, not at opening: the number of set bits of the high part, every padding bit
zero, and a sequence that starts at 0, ends at `events` and **strictly increases** (every
entry has at least one event). These read the whole section, `O(entries)` bits; a kernel
that takes multiplicities from a per-pair column never pays them.

The statistics, when the adjacency has a `.stats` section of kind 14. On opening: the
magic; then the record is ignored (§ 3.3) for another version or flags, a length above
that of version 1, or a binding that is not the file's. Otherwise: the exact length;
`nodes` and `entries` equal to the index's; `range_shift` equal to the rule of § 3.3 and
the reserved field zero; `max_degree` below 2^32; the lists of the buckets add up to
`nodes`, their entries and the range entries to `entries`; the entries of each bucket fit
its degrees (`lists[k]·2^(k−1) ≤ bucket_entries[k] ≤ lists[k]·(2^k − 1)`, and 0 for
bucket 0); `max_degree` lies in the last bucket that holds a list, `t` (bucket 0 when
there is no entry), and with `L = lists[t]`, `max_degree + (L − 1)·2^(t−1) ≤
bucket_entries[t] ≤ L·max_degree`; `loops ≤ entries`, `gap_bits ≤ 32·entries` and
`gap_bits + loops ≥ entries` (only the first entry of a list can have a gap of 0, and
only a loop); `hubs ≤ nodes` and `⌈hubs / 16⌉ ≤ hub_lines ≤ min(hubs, ⌈nodes / 16⌉)`;
in version 2, `in_max_degree` is 0 exactly when `entries` is, `in_max_degree ≤ min(nodes,
entries)` and `in_max_degree · nodes ≥ entries`, and with `c = ⌈entries / 4⌉` and
`C = ⌊(entries + 3·min(nodes, entries)) / 4⌋`, `entries + c ≤ in_data_bytes ≤
4·entries + C` (the control bytes and 1 to 4 bytes a word).
These make one stored form for the counts' shape; whether the counts are those of the
lists only a pass over the lists tells: `everygraph verify --deep` counts every field
again and compares (the in-lists in one pass in node order, 8 bytes a node), and reports
a record bound to other sections. The counts are
estimates to a reader that has not checked them so: none sizes a buffer that a decoder
writes into.

Across sections (the graph layer, when it opens a graph): a section named `<adj>.events`
has container kind 5, and a section of kind 5 is named `<adj>.events` for an adjacency
`<adj>` of the file. The adjacency of a result part (a quotient graph of a community
hierarchy) has the same three sections with kinds 11, 12 and 13 instead of 2, 3 and 5,
and the same rules between them (`eg-container.md` § 6, "Parts of a result"); on a directed graph, the out- and in-adjacency both have a `.events`
section or neither has, and their `events` are equal (each event lies once in each);
every per-event column has `events` rows, or `entries` rows when there is no `.events`
section. In a graph that sums its duplicates (`eg-container.md` § 6, "The multiplicity")
neither adjacency has a `.events` section, and the pairs of each are counted in its column
`edges`, each at least 1. `everygraph verify --deep` checks that a pair has one multiplicity, whether of
events or of counts, in the out- and the in-adjacency of a directed graph and in the lists
of both ends of an undirected one. A section named `<adj>.stats` has container kind 14, beside an `<adj>.index` of
kind 2, and a section of kind 14 is named so; the adjacency of a result has none.

Decoding: every read stays inside the data, and a record whose words do not end exactly
where the next byte offset says is an error. A reader is not required to detect a list
that decodes out of order (a gap that wraps past 2^32 in a damaged file): the container's
section hash (#28) covers what structure cannot.

The implementation decodes the same way with every decoder (scalar, SSSE3, NEON, wasm
`simd128`): for any bytes, valid or not, the same lists and the same errors; tested with
the correctness oracle's corpus, property tests and a fuzz target
(`crates/everygraph-format/fuzz`).

## 6. Versions

The version field changes when a reader of the previous version would misread the
bytes. A new flag needs a new version or a defined flag. A new block codec needs a codec
value that this revision does not define: a version-1 reader refuses the whole index at
open (`UnsupportedBlockCodec`) when any block has it, so the version field need not
change, and such a file is unreadable to version-1 readers. A reader
refuses what it does not know (unknown version, any flag this revision does not define —
bit 1 is defined, bit 0 is reserved and refused — any non-zero codec byte), it never
guesses. Node ids wider than 32 bits (DESIGN D3, a later build) are a new version:
words are 32-bit here. The `.events` section has its own version field, under the same
rule. The `.stats` section has one too, but since the section is optional a reader
ignores a record of a version it does not know instead of refusing the file (§ 3.3).
Version 2 appends the size of the in-lists; a reader of version 2 reads version 1 too.

**Revision 2 keeps version 1** for the index and the data. Revision 1's own text already
required every list to be strictly increasing (§ 1: `x_0 < x_1 < …`,
`w_j = x_j − x_{j−1} − 1`), so an equal neighbour was never a valid version-1 list,
whoever wrote it; a crafted word that wraps to an equal neighbour was invalid under
revision 1 too, and is left to the section hash (§ 5). Revision 2 therefore reads every
valid revision-1 file as revision 1 did, which is the test of the rule above. What it adds
is a defined flag — the path this section allows — and a section: bit 1 is set only on an
adjacency with a `.events` section, and a revision-1 reader refuses it, which is right,
since it would take every multiplicity as 1. For a graph without repeated pairs the
index and the data are byte for byte those of revision 1. Reserving flag bit 0 needs no
version either: every reader refuses it already.

## 7. Sizes measured

Bits per entry, index included (official run of #30,
`bench/results/codec/20261125T205810Z-21498df39590.jsonl`; the counts do not depend on
machine load): lj 17.99 (data 17.22, index 0.76), orkut 16.64 (16.41 + 0.23),
twitter-sym 16.09 (15.81 + 0.29), Friendster 23.17 (22.86 + 0.31). The issue's targets:
≤ 18.5 (lj), ≤ 17 (orkut, twitter-sym), ≤ 24 (Friendster); all four are met. These graphs
have no repeated pair, so they have no `.events` section.

The `.events` section, on an adjacency with `r = events / entries > 1`, takes `1 + r` bits
per entry when `r < 2`, and between `2 + ⌊log2 r⌋` and `3 + ⌊log2 r⌋` bits per entry
otherwise (arithmetic from § 2). Measured once: on college-msg, directed, `r` = 2.95,
the build of #35 wrote an `.events` section of 8,856 bytes, 3.49 bits per entry with its
header (`9f0476a5d069:lab/m2-08-build/results/college-msg-events.json`; a size, so the machine's load
does not change it). That
is the structure alone: the per-pair columns a graph with repeated pairs also stores (a
`float64` pair sum is 64 bits per entry) come on top (ADR 0028 compares both).

## 8. Decided here

- **No degree before each record.** The lab's records began with the degree as a LEB128;
  the entry offsets (required by ADR 0004, condition 4) give it without touching the
  data, so the prefix would store it twice. Dropping it saves 0.47 bits per entry on lj
  and 0.12 on orkut (data 17.69 → 17.22 and 16.54 → 16.41).
- **The first neighbour stays a Stream VByte word.** The issue's text had it as its own
  LEB128 of the 64-bit zigzag; that costs 0.10 bits per entry on lj and 0.04 on orkut,
  and was not what the lab measured. The 32-bit wrapping zigzag makes the word fit for
  every pair of `u32` ids, which the lab's 64-bit zigzag did only for `|x_0 − v| < 2^31`.
- **Per-list records, not one stream per block.** The A/B of #30 (single thread,
  interleaved): block framing ran `PageRank` 2–5% faster on lj and no faster on orkut, scanned
  orkut 30% slower and random lists 12–24% slower, for 0.2–1.2% fewer bytes; per-list
  records keep random access to one list a single read
  (`lab/m2-03-codec/results/framing.jsonl`).
- **No chunked records for long lists** (§ 4, #174): restart points inside a record
  gained nothing that hub lists held raw in memory do not give; the out-of-memory case
  is left to a later codec value.
- **Readers ignore unused control fields** instead of refusing them: every decoder then
  counts record lengths the same way without a check per record.
- **Pairs in the adjacency, events beside it** (ADR 0028), not equal neighbours in the
  lists: every kernel reads pairs at the bits per entry of § 7 and never deduplicates
  events, and an append can add events to an old pair without touching the base's lists.
- **Statistics per adjacency, in a section of their own** (§ 3.3), not one `graph.stats`
  section for the file: the in-adjacency added later (§ 3.2) brings its own, and the
  record stays a function of one adjacency's sections, bound to them by their hashes.
  Counts that the file already holds are not repeated. A record a reader cannot use is
  ignored, not refused: a later version adds counts without making older readers refuse
  new files. Bit lengths of gaps, not the real logarithm, keep `gap_bits` a count
  (docs/WORKER.md § 1): its mean is within one bit of the log-gap cost of
  `9f0476a5d069:lab/m1-09-hierarchy-order` (`⌊log2 g⌋ + 1` against `log2 g`).
- Targets need not be below `n`: the codec stores any sorted `u32` sets; that they are
  node ids of the same graph is the graph's invariant (oracle `targets_in_range`).
