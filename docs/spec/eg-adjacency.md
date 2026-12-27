# Compressed adjacency: byte layout, version 2

Status: specification for 0.1. It implements DESIGN D4 with the conditions of ADR 0004, as
[ADR 0042](../adr/0042-lines.md) amends them. The code is
`crates/everygraph-format/src/adjacency/`. Version 1 (blocks and two Elias–Fano sequences of
offsets) is no longer read: a file that holds it is built again (§ 6).

An **adjacency** is `n` sorted lists of `u32` (the neighbours of nodes `0 … n − 1`). It is
stored as two byte strings, the **index** and the **data**, and, when some pair of the
graph has more than one event, a third, the **events** (§ 3.1). The `.eg` container (#28)
keeps each as a section; nothing in them refers to the container, and each can be read
from any positional byte source. All integers are little-endian.

A list of 1 to 15 entries is **short**, a list of 16 entries or more is **long**. A **line**
covers 48 nodes: line `l` holds the nodes `48·l … 48·l + 47`, or fewer at the end.

Contents: 1 Lists (the data) · 2 Elias–Fano sequences · 3 The index (3.1 Pairs and
events, 3.2 The in-adjacency, 3.3 Statistics) · 4 Writers and readers · 5 What a reader
checks · 6 Versions · 7 Sizes measured · 8 Decided here.

---

## 1. Lists (the data)

The data is the concatenation of the lines, in order. A line has first the **records** of its
long lists, in node order, then its **short lists**, in node order. An empty list has no
bytes. Nothing precedes, separates or follows the lists.

The list of node `v` with `d ≥ 1` neighbours `x_0 < x_1 < … < x_{d−1}` is strictly
increasing: each neighbour once, because an adjacency stores pairs (§ 3.1).

### 1.1 A short list

Each entry `x` is stored as `(x − v) mod 2^32`, its `w` low bytes, least significant first. The
**width** `w ∈ {1, 2, 3, 4}` is one for the whole list: the fewest bytes that hold both
`x_0 − v` and `x_{d−1} − v`, the exact differences, as signed integers
(`−2^(8w−1) ≤ x − v < 2^(8w−1)`), and 4 when no width does (nodes `2^31` or more apart). So the
list takes `d·w` bytes, at most 60. A reader extends the sign of each entry to 32 bits and
adds `v` modulo `2^32`.

### 1.2 The record of a long list

The list becomes `d` **words**, in 32-bit wrapping arithmetic:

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

The form does not depend on `d`. A list of 3 entries is never stored so, but it shows the
bytes: node 5 with 3, 4, 300 has the words `zigzag32(3 − 5) = 3`, `4 − 3 − 1 = 0`,
`300 − 4 − 1 = 295`, of lengths 1, 1, 2 → control byte `0b00_01_00_00` = `0x10`, record
`10 03 00 27 01`.

## 2. Elias–Fano sequences

The `.events` section (§ 3.1) is one, and so is the sequence reserved for `sparse` (§ 3).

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

Header, lines, table. The length is exactly this:

```
offset  size            field
0       8               magic       "EGADJIDX"
8       4               version     2
12      4               flags       bit 1 `events` (§ 3.1); bit 0 reserved (below); every
                                    other bit 0
16      8               nodes       n, at most 2^32 − 1
24      8               entries     Σ d_v
32      8               data_bytes  length of the data
40      8               table       T: the length of the table, in units of 4 bytes
48      16              0
64      64·(⌈n/48⌉+1)   lines, then one last line
        4·T             the table of the long lists
```

**A line** is 64 bytes, at a multiple of 64 in the index:

```
word 0  bits 0–47    place    in the data: the line's records end there, its short lists
                              start there
        bits 48–63   low 16 bits of `first`, the line's first unit in the table
word 1  bits 0–46    entries  of all the lists before the line
        bit 47       wide     (below)
        bits 48–63   high 16 bits of `first`
bytes 16–63          48 node bytes, the one of node 48·l + i at 16 + i
```

The **last line** has `data_bytes` as its place, the header's `entries`, `T` as its first unit,
and zeros. The node bytes at `n` and above are 0. So an adjacency has at most `2^48 − 1` bytes of
data, `2^47 − 1` entries and `2^32 − 1` units; a writer that would pass a limit refuses.

**The node byte:**

| Value | Meaning |
|---|---|
| `0x00` | an empty list |
| `d << 2 \| (w − 1)`: `0x04` to `0x3F` | a short list of `d` entries of `w` bytes |
| `0x80` | a long list |
| `0x01` to `0x03`, `0x40` to `0x7F`, `0x81` to `0xFF` | free: a reader refuses them |

**The table** has one item for each long list, in node order: the pair `(E, S)`. `E` is the
entries of the long lists of its line up to and including this one. `S` is the bytes from the
start of its record to the place of the line, so `S` counts back. An item is 2 + 2 bytes (one
unit), or 8 + 8 bytes (four units, not always at a multiple of 8) in a line that is **wide**. A
line is wide exactly when it has a long list and the `E` of its last one or the `S` of its first
one is 65,536 or more.

**To find the list of node `v`,** with `i = v mod 48`, from the line of `v`, its node bytes
before `i` and at most two items:

- **Degree:** from the node byte; for a long list, its `E` less the `E` of the long list before
  it in the line (0 for the first).
- **Place of a short list:** `place + Σ d·w` over the short lists before it in the line.
- **Record of a long list:** from `place − S` to `place − S'`, with `S'` of the next long list of
  the line, or 0 for the last one.
- **Entry offset** (`Σ_{u<v} d_u`): the line's `entries`, plus `Σ d` over the short lists before
  `v` in the line, plus the `E` of the last long list before it. It holds for `v = n` too. It
  indexes the per-pair edge columns (§ 3.1, #37): the order of the entries is by node, then by
  neighbour, whatever the order of the bytes.

**Example:** seven lists.

| Node | List | Node byte | Data |
|---|---|---|---|
| 0 | 1, 2 | `08` | `01 02` |
| 1 | – | `00` | |
| 2 | 0, 300 | `09` | `FE FF 2A 01` |
| 3 | 10, 11 … 25 | `80` | before the short ones: `00 00 00 00 0E`, then 15 × `00` |
| 4 | 4 | `04` | `00` |
| 5 | 70000 | `06` | `6B 11 01` |
| 6 | 4294967295 | `07` | `F9 FF FF FF` |

`n` = 7, `entries` = 23, `data_bytes` = 34, `T` = 1. Line 0: `14 00 00 00 00 00 00 00`, 8 zeros,
`08 00 09 80 04 06 07`, 41 zeros. The last line: `22 00 00 00 00 00 01 00`,
`17 00 00 00 00 00 00 00`, 48 zeros. The table: `10 00 14 00`. The entry offset of node 5 is
0 + (2 + 0 + 2 + 1) + 16 = 21.

**Flag bit 1, `events`,** is set exactly when the adjacency has a `.events` section
(§ 3.1). It makes the presence of the section part of the index, so that a lost section is
an error and not another valid graph.

**Flag bit 0, `sparse`, is reserved for segments** (ADR 0028; issue #111). The lines then cover
only the nodes that have a list: line `l` holds those of ranks `48·l … 48·l + 47`. An Elias–Fano
sequence (§ 2) of these nodes comes after the table, and the 8 bytes at 48 hold their number. The
differences of § 1 still count from the node. Until #111 no writer sets the bit, and a reader
refuses it as it refuses every flag that is not defined (§ 6).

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
8       4        version        3
12      4        flags          0 (no flag is defined in version 3)
16      32       sections       the binding to the index and data (below)
48      8        nodes          the index's nodes
56      8        entries        the index's entries
64      8        max_degree     the longest list
72      8        loops          entries of a node in its own list
80      8        gap_bits       the log-gap bits (below)
88      8        hubs           lists with d · nodes > entries: longer than the mean
96      8        hub_groups     groups (below) that hold at least one hub
104     8        in_max_degree  the longest in-list (below)
112     8        in_data_bytes  the bytes of the in-lists' data part (below)
120     4        range_shift    s: a range holds 2^s nodes (below)
124     4        reserved       0
128     33 × 8   lists          lists per degree bucket k, k = 0 … 32
392     33 × 8   bucket_entries entries of those lists, per bucket
656     r × 8    range_entries  entries of the lists of each range, in node order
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
  `in_data_bytes` the length of their data part as § 1 encodes it: the sum over `t` of
  `d_t·w_t` for a short list (§ 1.1), and of `⌈d_t/4⌉` and the bytes of its words for a long
  one (§ 1.2). For the out-adjacency of a directed graph they are the
  in-adjacency's (§ 3.2), whether the file holds it or not; for an in-adjacency they are
  the out-adjacency's; for an undirected graph they are its own lists.
- **Unchecked counts.** A planner reads `max_degree` and the in-lists as a record gives
  them, checked only by the rules of § 5, so a record can say less than the lists hold.
  The run sizes every buffer from the index and the lists it reads, under the memory
  budget's ledger: a record that lies low turns a plan that fits into a typed refusal
  during the run, never into more memory than the budget.
- **Groups.** Group `i` holds the nodes `16·i … 16·i + 15`. Sixteen nodes is a fixed
  resolution of id locality, neither the line of § 3 nor the size of a cache line: a reader
  that needs the count at another width counts it from the index. At this resolution, the
  packing factor of Balaji and Lucia (IISWC 2018, Algorithm 2) is
  `hub_groups / ⌈hubs / 16⌉`.

A record is `656 + 8r` bytes, at most 8,848.

**A reader uses a record only when it can trust all of it, and otherwise reads the
section as absent** (the section is optional, and its degree counts come again from the
index): a record of a version or flags it does not know, a record longer than its
length, and a record whose `sections` is not the binding of the file's index and
data are ignored, never an error. Other counts are a new version of the record within this
kind. A record of version 3 that is shorter than its length, or whose counts break a
rule of § 5, is an error.

Each field names its reader (a field without one is not written):

| Field | Reader |
|---|---|
| `nodes`, `entries` | they bind the record to its index; their ratio, the entries per node, chooses a flat index (#337) |
| `max_degree` | the registry's memory formulas: a reader's longest batch, a merge task, the long lists of a wave (#418, #424) |
| `lists`, `bucket_entries` | the graph profile's degree histogram (#183); the registry's formulas over the lists and entries above a degree (#444, #316); hub residency |
| `loops` | the graph profile; `verify` against the provenance `self_loops` |
| `gap_bits`, `hubs`, `hub_groups` | the choice to offer a reorder, and its line in `explain` (#179) |
| `range_entries` | partition-centric layouts (#22) |
| `in_max_degree`, `in_data_bytes` | the planner's bound of the in-lists a directed file does not hold, which a call builds: their readers and the bytes they hold (#424) |

Not stored, because the file already holds them: the bytes of each section (the table of
contents), the events and the largest number of events of an entry (§ 3.1, and the
provenance parameter `multiplicity.max`, `eg-container.md` § 6). Counts that depend on results (the largest
component, the levels of a BFS or a k-core) are not counts of the build: they come from
stored results (`everygraph_engine::hints`).

## 4. Writers and readers

**A writer is a function of the lists.** The form of a list, its width and every byte of a line
depend on the lists of that line alone, never on sampling, timing, the thread count or the
memory budget. Equal input gives equal bytes (DESIGN D7, D14), so "compacted" and "built in one
ingest" are the same bytes for the same history, and a merge of segments (#111) can be checked
by encoding again. The `.events` section is a pure function of the multiplicities.

**A writer holds a line, never its records.** A record goes out when its list is known. Beside
what is written, the open line needs its 48 node bytes, at most 2,880 bytes of short lists
(48 · 60) and at most 48 items. A line itself has no bound: on twitter-sym the heaviest one has
51 million entries. A build in parallel may cut the nodes anywhere: a part gives its whole lines
with starts from 0, and, of the line at each of its ends, the records and the short lists apart;
one pass in node order joins the ends and adds the starts.

**The list is the unit of encoding, of input and of memory.** There are no blocks. A pass takes
its lists in batches: a batch closes before the list that would take it past 65,536 entries, or
at 65,536 nodes, and a longer list is a batch of its own. A batch, a task and a read may start
and end at any node. The bytes of consecutive lists inside one line are two runs, the records
and the short lists. The order of result-bearing reductions is not taken from the file: it is
fixed by reduction blocks of node ranges that are a function of the graph, never of the lines,
the batch size, the thread count, the memory budget or the storage format (the edge-map
framework, #44, and PageRank, #47). So encoding again, merging segments or compacting never
changes a result (DESIGN D14).

**No restart points inside a record** (#174, `9f0476a5d069:lab/m1-17-chunked-hub-records/README.md`).
A record is decoded from its start. A reader splits the work on a long list in other ways: prefix
decode stops near the entry a body needs, and a list decoded once can be handed out in parts. The
decision rests on these exploratory counts and interleaved times (16 threads unless said):

- The decode surplus of compressed BFS is 1.47–2.04× the entries examined on orkut,
  twitter-sym and Friendster, and 1.67–1.76× for components, all of it the overshoot of prefix
  decode's pieces. Long lists decoded by one task cost 1.00–1.08× in a span model of BFS and
  components on eight graphs of four families (1.24× on the smallest, rmat-20-a570).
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

The case left, an intersection against a hub that is not held raw, can be served later by a form
of its own, with a chunk directory, under a free node byte (§ 6).

## 5. What a reader checks

**Opening the index.** The bytes are read once into memory. The container's hash and the rules
below are checked on that copy, never on a file map, which another process can change after the
check. The header first: the magic, version and flags; zeros at 48 to 63; `nodes < 2^32`; the
exact length, computed with overflow checks; the first line starts at entry 0 and unit 0, and the
last line is as § 3 says. Then each line in order:

1. Its node bytes are valid, and 0 at `n` and above.
2. From its first unit to the first unit of the next line are as many units as its long lists
   need, and they lie **inside the table. Only then are its items read.**
3. Each long degree is 16 to 2^32 − 1. `S` falls from item to item, and each record length `r`
   fits its degree `d`: `⌈d/4⌉ + d ≤ r ≤ ⌈d/4⌉ + 4d`. The line is wide only when it must be.
4. Its place less its first `S` is where the lists of the line before end, and its entries are
   those of the next line less its own. The last line's place is where the last list ends.

Then the data length must equal `data_bytes`. After this no degree, place or length that a reader
takes from the index is outside the data. A refusal names the rule and the nodes of the line
(`nodes 48..96: the degree of a long list`), or those of two lines that do not agree, where the
bytes cannot tell which of them changed (`nodes 0..96: the place in the data`).

**Reading a list.** What a read gives comes from the bytes of its list alone, and no read passes
the end of the data. A short list must strictly increase. A record that is read to its end must
end exactly where the index says, and a read that stops earlier must not pass that end. A refusal
names the node. A reader is not required to detect a record whose words wrap past 2^32, so that
its list does not increase, nor a target of `n` or more, which is the graph's rule and not the
codec's (§ 8).

**What the data can hide.** Only `everygraph verify` reads the hash of the data. The part of the
changed bits of the data that a read does not see, but gives as a wrong list, is 68 to 78 % on
five graphs (exploratory, ADR 0042). Without the check that a short list increases it would be
99 % on roadNet-CA. `verify` also refuses a
short list that is wider than it must be: such a list reads well, but no writer makes it.

**The events,** when flag bit 1 is set (a `.events` section without the flag, and the flag
without a `.events` section, are errors). On opening: the magic, version and flags; `entries` equal to the index's;
`events > entries` (a section in which every entry has one event is refused, so that a
graph has one stored form); the exact length, computed with checked arithmetic (`events`
is any `u64` and `l` can reach 63, so `len·l` and `U >> l` are computed in 128 bits or
refused on overflow). At the first use of the section, before any value read from it is
returned, not at opening: the number of set bits of the high part, every padding bit
zero, and a sequence that starts at 0, ends at `events` and **strictly increases** (every
entry has at least one event). These read the whole section, `O(entries)` bits; a kernel
that takes multiplicities from a per-pair column never pays them.

**The statistics,** when the adjacency has a `.stats` section of kind 14. On opening: the
magic; then the record is ignored (§ 3.3) for another version or flags, a length above
its own, or a binding that is not the file's. Otherwise: the exact length;
`nodes` and `entries` equal to the index's; `range_shift` equal to the rule of § 3.3 and
the reserved field zero; `max_degree` below 2^32; the lists of the buckets add up to
`nodes`, their entries and the range entries to `entries`; the entries of each bucket fit
its degrees (`lists[k]·2^(k−1) ≤ bucket_entries[k] ≤ lists[k]·(2^k − 1)`, and 0 for
bucket 0); `max_degree` lies in the last bucket that holds a list, `t` (bucket 0 when
there is no entry), and with `L = lists[t]`, `max_degree + (L − 1)·2^(t−1) ≤
bucket_entries[t] ≤ L·max_degree`; `loops ≤ entries`, `gap_bits ≤ 32·entries` and
`gap_bits + loops ≥ entries` (only the first entry of a list can have a gap of 0, and
only a loop); `hubs ≤ nodes` and `⌈hubs / 16⌉ ≤ hub_groups ≤ min(hubs, ⌈nodes / 16⌉)`;
`in_max_degree` is 0 exactly when `entries` is, `in_max_degree ≤ min(nodes, entries)` and
`in_max_degree · nodes ≥ entries`. An entry of the in-lists takes 1 to 4 bytes, and only long
lists have control bytes: `entries ≤ in_data_bytes ≤ 4·entries` when `in_max_degree ≤ 15`,
else `entries + ⌈in_max_degree / 4⌉ ≤ in_data_bytes ≤ 4·entries + ⌊5·entries / 17⌋` (the
longest list has that many control bytes, and no list of 16 entries or more has more for each
entry than one of 17 entries, 5).
These make one stored form for the counts' shape; whether the counts are those of the
lists only a pass over the lists tells: `everygraph verify --deep` counts every field
again and compares (the in-lists in one pass in node order, 9 bytes a node), and reports
a record bound to other sections. The counts are
estimates to a reader that has not checked them so: none sizes a buffer that a decoder
writes into.

**Across sections** (the graph layer, when it opens a graph): a section named `<adj>.events`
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

The implementation reads the same way with every decoder (scalar, SSSE3, NEON, wasm
`simd128`): for any bytes, valid or not, the same lists and the same errors; tested with
the correctness oracle's corpus, property tests and a fuzz target
(`crates/everygraph-format/fuzz`), and against a reader and a writer in plain Python, written
from this text (`tools/check_adjacency_python.py`).

## 6. Versions

The version field of the index changes when a reader of the version before would misread the
bytes. A reader refuses what it does not know, and never guesses: an unknown version, a flag that
§ 3 does not define (bit 1 is defined, bit 0 is reserved and refused), a free node byte. A new
form of list takes a free node byte: a reader without it refuses the whole index when it opens
it, so the version need not change. Node ids wider than 32 bits (DESIGN D3, a later build) are a
new version: words and differences are 32-bit here.

**Version 2 replaces version 1** (ADR 0042). No format is frozen before #273: a file with an index
of version 1 is refused with "build it again", and no reader of it is kept.

The `.events` section has its own version field, under the same rule. The `.stats` section has one
too, but since the section is optional a reader ignores a record of a version it does not know
instead of refusing the file (§ 3.3).

## 7. Sizes measured

Bytes of index and data of one adjacency, which depend on the lists alone (ADR 0042 has the change
against version 1, −12.6 to +14.3 % on the graphs above 3 MB):

| Graph | Data | Lines | Table | Bits an entry |
|---|--:|--:|--:|--:|
| roadNet-CA | 8,582,444 | 2,620,352 | 0 | 16.20 |
| web-google, out | 14,562,226 | 1,167,744 | 288,060 | 25.10 |
| rmat-20-a570 | 62,621,956 | 860,992 | 703,328 | 16.35 |
| forest-20 | 7,563,173 | 1,398,208 | 8 | 28.36 |
| com-livejournal | 151,744,456 | 5,330,688 | 4,504,848 | 18.64 |
| com-orkut | 481,611,685 | 4,096,704 | 9,925,112 | 16.92 |

An index takes 10.7 bits a node for its lines, and 32 bits for each long list, or 128 in a wide
line.

The `.events` section, on an adjacency with `r = events / entries > 1`, takes `1 + r` bits
per entry when `r < 2`, and between `2 + ⌊log2 r⌋` and `3 + ⌊log2 r⌋` bits per entry
otherwise (arithmetic from § 2). Measured once: on college-msg, directed, `r` = 2.95,
the build of #35 wrote an `.events` section of 8,856 bytes, 3.49 bits per entry with its
header (`9f0476a5d069:lab/m2-08-build/results/college-msg-events.json`; a size, so the machine's load
does not change it). That
is the structure alone: the per-pair columns a graph with repeated pairs also stores (a
`float64` pair sum is 64 bits per entry) come on top (ADR 0028 compares both).

## 8. Decided here

The reasons of the lines, of the two forms of list and of their price are in ADR 0042. The
choices inside them:

- **48 nodes a line.** The line is one cache line and one miss. With 32 nodes roadNet-CA grows by
  7.1 % against version 1, not by 4.1 %; 64 nodes would need two cache lines.
- **Up to 15 entries a short list,** the most that the node byte counts. Against 8, the data
  changes by −0.7 to +0.4 % and a scan takes up to 19 % fewer instructions.
- **Records first, then short lists.** The other order has the same bytes and the same reads, but a
  record then has no place until every later short list of its line is known, and a writer would
  hold the line.
- **The table is in the index,** so that degrees and places need no data and are all checked at
  open.
- **Items of 2 + 2 and 8 + 8 bytes only.** A third size would save at most 384 bytes in a line,
  and would wait for a graph of 2^32 entries to be tested.
- **The first neighbour of a record is a Stream VByte word,** as its gaps are. The 32-bit
  wrapping zigzag makes it fit for every pair of `u32` ids.
- **Readers ignore unused control fields** of a record instead of refusing them: every decoder
  then counts record lengths the same way without a check per record.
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
