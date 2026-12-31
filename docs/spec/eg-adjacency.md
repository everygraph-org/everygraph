# Compressed adjacency: byte layout, version 2

An **adjacency** is `n` sorted lists of `u32`, the neighbours of nodes `0 … n − 1`. It is
stored as two byte strings, the **index** and the **data**. When some pair of the graph has
more than one event there is a third, the **events** (§ 3.1). The `.eg` container keeps each
one as a section (`eg-container.md` § 5). Nothing in them refers to the container, and each
can be read from any source of bytes by position. All integers are little-endian.

`crates/everygraph-format/src/adjacency/` writes and reads this format.
`tools/check_adjacency_python.py` is a reader and a writer in plain Python, made from this
text alone.

A list of 1 to 15 entries is **short**, a list of 16 entries or more is **long**. A **line**
covers 48 nodes: line `l` holds the nodes `48·l … 48·l + 47`, or fewer at the end.

Contents: 1 Lists (the data) · 2 Elias–Fano sequences · 3 The index (3.1 Pairs and
events, 3.2 The in-adjacency, 3.3 Statistics) · 4 Writers and readers · 5 What a reader
checks · 6 Versions · 7 Sizes · 8 Decided here.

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

The offsets of the `.events` section (§ 3.1) are stored in this form.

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
  indexes the per-pair edge columns (§ 3.1): the order of the entries is by node, then by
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

**Flag bit 0, `sparse`,** is reserved for segments, which are not built (`eg-container.md` § 13).
No writer sets it, and a reader refuses it as it refuses every flag that is not defined (§ 6).

### 3.1 Pairs and events

An adjacency stores **pairs**: the list of `v` holds each neighbour once, whatever the number of
**events** of the pair (input rows stored as edges, `graph-semantics.md` § 1). The neighbours
are in increasing internal id (§ 1). When some pair has more than one event, the index sets flag
bit 1 and the section `<name>.events` holds, for each entry in entry order, the number of events
of the entries before it, then `events`. `<name>` is the adjacency's name:
`adjacency.out.events` is beside `adjacency.out.index` and `adjacency.out.data`. Its container
kind is 5, or 13 for the adjacency of a result part (`eg-container.md` § 6).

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
in the storage order of `graph-semantics.md` § 2.5. **Per-event columns** (a time, the weight of
each row under `duplicates="events"`, the edge id that reaches a cold column) are indexed by event
offset. **Per-pair columns** (aggregates over a pair's events, the `edges` column of
`duplicates="sum"`) are indexed by entry offset (`eg-columns.md` § 6).

A graph whose every pair has one stored event has **no `.events` section** and flag bit 1 clear.
That is any graph read with `duplicates="collapse"` or `"sum"`, and any input without a repeated
pair. Its event offsets are its entry offsets, and a per-event column is then also a per-pair one.
A writer never writes a `.events` section in which every entry has one event.

The number of stored events is the multiplicity of the pair (`graph-semantics.md` § 1), except
under `"sum"`, where the multiplicity is the `edges` column (`graph-semantics.md` § 2.4). A
reader of this format alone cannot tell the two apart; the graph layer must.

`events` counts the events *of this adjacency*. On an undirected graph each event of a pair
`{u, v}` with `u ≠ v` is in the ranges of both entries, the one in the list of `u` and the one
in the list of `v`, in the same order. So `events` of the out-adjacency is `2·num_edges` minus
the events of kept loops. Each adjacency of a graph has its own `.events` section when the graph
has repeated pairs, and its own event offsets.

### 3.2 The in-adjacency

A directed graph also stores its **in-adjacency** (ADR 0006): the adjacency named
`adjacency.in`, with the sections `adjacency.in.index`, `adjacency.in.data` and, when the
out-adjacency has one, `adjacency.in.events`, in the format of this document. The list of `v`
holds, in increasing order, every `u` whose out-list holds `v`. A kept loop is the entry `v` in
both lists of `v`. Each entry has the stored events of the same pair, in the same order. So its
`.events` section exists exactly when the out-adjacency's does, with the same `events` (§ 5).

The in-adjacency is a function of the out-adjacency alone. The build writes it unless it is told
not to, and an update of the container can add it later: the bytes are the same either way. It
does not enter the graph identity (`eg-container.md` § 6), so adding it keeps the identity and
the stored results. An undirected graph has no in-adjacency.

### 3.3 Statistics

Each adjacency of a graph may have a **`.stats` section**: `<name>.stats` (container kind 14),
beside `<name>.index`. It holds counts of the lists that a planner and `explain` read without a
pass over the lists. The build writes one for each adjacency that it writes, and counts it in
the pass that writes the index. It is a function of the index and the data alone.

The section is optional. A reader that finds none takes from one pass over the index what the
index gives: every field but `loops`, `gap_bits` and the in-lists. The others are then not
known, never 0. The section does not enter the graph identity (`eg-container.md` § 6), and
`compact` copies it as any section.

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
  `<name>.index` and `<name>.data`, in this order: the sections that were counted. A record says
  nothing of an index or data written after it. A writer that replaces the index or the data
  writes the record again or removes it.
- **Degree buckets.** Bucket 0 holds the empty lists; bucket `k ≥ 1` the lists of
  `2^(k−1)` to `2^k − 1` entries. The lists and entries of at least `2^j` entries are
  the sums over the buckets above `j`.
- **Ranges.** `s` is the smallest integer with `⌈nodes / 2^s⌉ ≤ 1024`. Range `i` holds the
  nodes `i·2^s … min((i + 1)·2^s, nodes) − 1`; there are `r = ⌈nodes / 2^s⌉` ranges, none
  for a graph of no node.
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
- **Unchecked counts.** A planner reads `max_degree` and the in-lists as a record gives them,
  checked only by the rules of § 5, so a record can say less than the lists hold. The run sizes
  every buffer from the index and the lists that it reads, under the ledger of the memory
  budget. So a record that is too low turns a plan that fits into a refusal during the run,
  never into more memory than the budget.
- **Groups.** Group `i` holds the nodes `16·i … 16·i + 15`: a fixed resolution of the locality of
  ids, which is neither the line of § 3 nor a cache line.

A record is `656 + 8r` bytes, at most 8,848.

**A reader uses a record only when it can trust all of it, and otherwise reads the section as
absent.** It ignores, and never refuses, a record of a version or flags that it does not know, a
record longer than its length, and a record whose `sections` is not the binding of the file's
index and data. Other counts are a new version of the record within this kind. A record of
version 3 that is shorter than its length, or whose counts break a rule of § 5, is an error.

The planner reads `max_degree`, `lists` and `bucket_entries` for the memory that a call
declares, and `in_max_degree` and `in_data_bytes` for the in-lists that a directed file does not
hold and a call builds. `verify` compares `loops` with the provenance. `gap_bits`, `hubs` and
`hub_groups` are for the offer of a reorder (#438) and `range_entries` for partition-centric
layouts (#1057): nothing reads them yet.

The record does not repeat what the file already holds: the bytes of each section are in the
table of contents, the events are in § 3.1, and the largest multiplicity is the provenance
parameter `multiplicity.max` (`eg-container.md` § 6). A count that depends on a result, such as
the size of the largest component, comes from the stored result.

## 4. Writers and readers

**A writer is a function of the lists.** The form of a list, its width and every byte of a line
depend on the lists of that line alone, never on sampling, timing, the thread count or the memory
budget. Equal input gives equal bytes. The `.events` section is a pure function of the
multiplicities.

**A writer holds a line, never its records.** A record goes out when its list is known. Beside
what is written, the open line needs its 48 node bytes, at most 2,880 bytes of short lists (48 ·
60) and at most 48 items. A line itself has no bound: one line can hold most of the entries of a
graph. A build in parallel may cut the nodes anywhere. A part gives its whole lines with starts
from 0, and, of the line at each of its ends, the records and the short lists apart; one pass in
node order joins the ends and adds the starts.

**The list is the unit of encoding, of input and of memory.** There are no blocks. A pass takes
its lists in batches: a batch closes before the list that would take it past 65,536 entries, or
at 65,536 nodes, and a longer list is a batch of its own. A batch, a task and a read may start
and end at any node. The bytes of consecutive lists inside one line are two runs, the records
and the short lists.

**The order of a reduction is not in the file.** Reduction blocks fix it: ranges of nodes that
are a function of the graph, never of the lines, the batch size, the thread count, the memory
budget or the storage format (`numerics.md`, R4). So encoding again or compacting never changes
a result.

**No restart points inside a record.** A record is decoded from its start. A reader splits the
work on a long list in other ways: prefix decode stops near the entry that a body needs, and a
list decoded once can be handed out in parts. Chunks of 256 to 4,096 entries, each decodable
alone, gave no gain on five kernels; they gain only when one query reads one hub (exploratory,
`9f0476a5d069:lab/m1-17-chunked-hub-records/README.md`). A form with a chunk directory for that
case can take a free node byte (§ 6).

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

**What the form of a list can hide.** Of the changed bits of the data, 68 to 78 % give a wrong list
that has the right form, on five graphs (exploratory, ADR 0004). So a reader checks each block of
the data before it reads a list of it (`eg-container.md` § 7). `verify --deep` also refuses a short
list that is wider than it must be: such a list reads well, but no writer makes it.

**The events,** when flag bit 1 is set (a `.events` section without the flag, and the flag
without a `.events` section, are errors). On opening: the magic, version and flags; `entries`
equal to the index's; `events > entries` (a section in which every entry has one event is
refused, so that a graph has one stored form); the exact length, computed with checked
arithmetic (`events` is any `u64` and `l` can reach 63, so `len·l` and `U >> l` are computed in
128 bits or refused on overflow). At the first use of the section, before any value read from it
is returned, not at opening: the number of set bits of the high part, every padding bit zero,
and a sequence that starts at 0, ends at `events` and **strictly increases** (every entry has at
least one event). These read the whole section, `O(entries)` bits; a kernel that takes
multiplicities from a per-pair column never pays them. A reader of a few entries, which decodes
no others, may check less: the number of set bits, and of the values that it returns that they
increase strictly, that the first of all is 0 and the last `events`, and that none is above
`events`. It returns no value that breaks these, and does not detect what it does not read.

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
a record bound to other sections. For a reader that has not checked them so, the counts are
estimates: none sizes a buffer that a decoder writes into.

**Across sections** (the graph layer, when it opens a graph):

- A section named `<adj>.events` has container kind 5, and a section of kind 5 is named
  `<adj>.events` for an adjacency `<adj>` of the file. A section named `<adj>.stats` has kind 14,
  beside an `<adj>.index` of kind 2, and a section of kind 14 is named so.
- The adjacency of a result part (a quotient graph of a community hierarchy) has the same three
  sections with kinds 11, 12 and 13 instead of 2, 3 and 5, and the same rules between them
  (`eg-container.md` § 6, "Parts of a result"). It has no `.stats` section.
- On a directed graph, the out- and the in-adjacency both have a `.events` section or neither has,
  and their `events` are equal: each event lies once in each.
- Every per-event column has `events` rows, or `entries` rows when there is no `.events` section.
- In a graph that sums its duplicates (`eg-container.md` § 6, "The multiplicity") neither
  adjacency has a `.events` section, and the pairs of each are counted in its column `edges`,
  each at least 1.
- `everygraph verify --deep` checks that a pair has one multiplicity, whether of events or of
  counts, in the out- and the in-adjacency of a directed graph, and in the lists of both ends of
  an undirected one.

Every decoder (scalar, SSSE3, NEON, wasm `simd128`) gives, for any bytes, valid or not, the same
lists and the same errors.

## 6. Versions

Each change of the bytes gives the graph file another number, and a reader opens one number only
(`eg-container.md` § 10). The version field of the index says which layout the index has where it
is read alone, and changes when a reader of the version before would misread the bytes. A reader
refuses what it does not know, and never guesses: an unknown version, a flag that § 3 does not
define (bit 0 is reserved and refused), a free node byte. A new form of list takes a free node
byte: a reader without it refuses the whole index when it opens it, so the version of the index
need not change.
Node ids wider than 32 bits need a new version: words and differences are 32-bit here.

The `.events` section has its own version field, under the same rule. The `.stats` section has one
too, but the section is optional, so a reader ignores a record of a version that it does not know
instead of refusing the file (§ 3.3).

## 7. Sizes

The lines take 10.7 bits a node. Each long list takes 32 bits more, or 128 in a wide line. The
data depends on the lists. Index and data together take 16.2 bits an entry on a road network, and
16.9 and 18.6 on two social networks (ADR 0004).

The `.events` section, with `r = events / entries > 1`, takes `1 + r` bits an entry when
`r < 2`, and between `2 + ⌊log2 r⌋` and `3 + ⌊log2 r⌋` bits an entry otherwise (from § 2). The
columns of a graph with repeated pairs come on top (ADR 0028).

## 8. Decided here

ADR 0004 holds the reasons of the lines, of the two forms of list and of their price. The choices
inside them:

- **48 nodes a line.** A line is one cache line, and one miss. 32 nodes a line take more bytes
  on a graph of short lists; 64 nodes would need two cache lines.
- **Up to 15 entries a short list,** the most that the node byte counts. A limit of 8 changes
  the size of the data by less than 1 %, and makes a scan slower.
- **Records first, then short lists.** The other order has the same bytes and the same reads,
  but a record then has no place until every later short list of its line is known, and a writer
  would hold the line.
- **The table is in the index,** so that degrees and places need no data and are all checked at
  open.
- **Items of 2 + 2 and 8 + 8 bytes only.** A third size would save at most 384 bytes in a line,
  and would wait for a graph of 2^32 entries to be tested.
- **The first neighbour of a record is a Stream VByte word,** as its gaps are. The 32-bit
  wrapping zigzag makes it fit for every pair of `u32` ids.
- **Readers ignore unused control fields** of a record instead of refusing them: every decoder
  then counts record lengths the same way without a check per record.
- **Pairs in the adjacency, events beside it** (ADR 0028), not equal neighbours in the lists: no
  kernel that reads pairs pays for the events.
- **Statistics per adjacency, in a section of their own** (§ 3.3), not one section for the file:
  an in-adjacency added later (§ 3.2) brings its own, and the record is a function of one
  adjacency's sections, bound to them by their hashes. A reader ignores a record that it cannot
  use: the counts are for a plan, and a graph is whole without them.
- **Bit lengths of gaps, not logarithms,** keep `gap_bits` a count. Its mean is within one bit
  of the mean logarithm of the gap.
- **Targets need not be below `n`.** The codec stores any sorted sets of `u32`. That they are
  node ids of the same graph is a rule of the graph, which `verify --deep` checks.
