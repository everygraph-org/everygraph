# ADR 0004: adjacency is stored compressed, in lines of 48 nodes

- **Status:** accepted
- **Open:** #438, lists streamed from the file, runs under a budget, weights and events
- **Open:** #866, the size of the files, and a processor without SSSE3
- **Open:** #438, compressed against raw on web, weighted and directed graphs, and when a decoded
  copy pays
- **Open:** #100, whether point queries need a flat index

## Context

Every operation reads the lists of neighbours, so their form decides the size of a file, the
memory of a run and most of its time. Plain arrays are simple and take twice the space. A
compressed list takes less, and must be found and decoded. Most nodes of most graphs have a
short list: a road graph has 2 or 3 entries for a node, and a web or citation graph has many
nodes with fewer than 16. For those, to find the list can cost more than to read it.

## Decision

**A graph file stores its lists compressed, and every operation runs on that form by default.**
`docs/spec/eg-adjacency.md` owns the bytes. The form rests on these points:

- **A line of 64 bytes covers 48 nodes** and fills one cache line. It holds a place in the
  data, the number of entries before it, and one byte for each node.
- **A list of 1 to 15 entries is short:** each entry is its difference from the node, in 1 to 4
  bytes, with one width for the list. **A longer list is a record:** the first neighbour
  relative to the node, then the gaps, coded with Stream VByte.
- **The long records of a line come first, then its short lists.** A writer sends a record out
  at once and never holds a whole line.
- **The list is the unit of encoding and of memory.** There are no blocks. A task may start at
  any node.
- **The order of the entries is the order of the pairs** (ADR 0028), so weights, times and the
  identity of the graph do not depend on the form of the lists.

It holds under six conditions, which code and documents cite by number:

1. **A list is found with one read of the index,** or two when it is long.
2. **A scan decodes batches of lists before the body of the kernel runs,** never one list at a
   time in turn with the kernel. A batch closes before the list that would take it past 65,536
   entries, or at 65,536 nodes; a longer list is alone.
3. **A query with a budget decodes the start of a list,** not the whole list.
4. **The degree of a node comes from the index alone,** with no read of the data.
5. **A raw copy in memory is a decode cache, a tier of the planner.** It is built only when the
   caller asks for it. A session that already holds one uses it for BFS.
6. **A flat index, 16 bytes for each node, is only a derived copy in memory** and never part of
   a file. It is not built: no measurement on lines shows a use for it.

**A block is checked at its first read.** Beside each section the file holds an XXH3-64 value of
each block of 4 KiB, and a value of each page of these values. A process that reads a block for
the first time checks it before it uses a byte. A block that is not what was written ends the run
with the name of the section, and nothing is kept. There is no setting that leaves the check out.
One bit a block and the values of the pages are in the ledger from the opening of the file, and
the plan counts them: 1/32,768 of the file. `docs/spec/eg-container.md` § 7 owns the rule, for the
lists and for every other section.

The index is read once into the ledger, and its hash and its rules are checked on that copy,
because another process can change a mapped file after a check. Each read of a short list checks
that its entries rise.

**One writer and one reader.** A file with an earlier form of the index is refused with "build
it again", until the formats freeze (#273).

A reader that takes many lists here and there (`Adjacency::decode_picked`) works in groups of
16: first their lines, then the first bytes of their lists, then the decoding, so that the cache
misses of a group overlap. It does so only when the adjacency is larger than a cache near the
core.

## Why

**Compressed instead of raw.** The index and the data take 16.2 bits an entry on roadNet-CA,
16.9 on com-orkut and 18.6 on com-livejournal. Plain arrays take 32 bits an entry and 64 more
for each node.

- On lines, at 16 threads, in memory, the time over that of plain arrays is 0.95 for PageRank,
  1.07 for components and SSSP, 1.10 for k-core, 1.23 for BFS and 1.24 for a random read
  (geometric mean of eight graphs, exploratory). Leiden takes 0.99 to 1.04 times (four social
  graphs, with an index that was slower to read).
- Under a memory limit that the raw arrays pass and the compressed ones do not, compressed is
  1.2 to 1.9 times faster for PageRank (twitter-2010 made symmetric at 8 GB, Friendster at 12 GB)
  and 5.4 to 8.8 times for components and BFS on Friendster. BFS on the first is 1.5 times
  slower.
- A scan at 16 threads waits for memory with raw arrays, and for the processor with compressed
  ones. Decoding in batches carries this: list by list, PageRank on orkut takes 1.38 times as
  long.

**Lines instead of a better reader of an Elias–Fano index.** Both were built and measured in
one program (16 threads, eight graphs, exploratory). Lines take 14 % less time on PageRank, 11
on components, 19 on BFS, 9 on SSSP, 13 on k-core and 46 on a random read. In 2 of 151 cases
they lose more than 2 %, both on com-orkut, where a list costs three misses in a row. They cost
−12.6 to +14.3 % in bytes on the graphs above 3 MB. No form is the best on every graph; lines
have the smaller harm in their worst case, which is the rule of ADR 0039.

**A check of each block, because the form of a list does not show the damage.** Without it, 68 to
78 % of the changed bits in the data give a wrong list with no error (five graphs).

- **XXH3-64 finds what a disk or a network does,** at 0.65 instructions a byte. BLAKE3 takes 3.2
  with AVX2 and 15.9 where it has no vector code, as in a browser. What it adds, that nobody can
  make another block with the same value, protects nothing here: who changes the file can write
  the hash again. The table keeps a BLAKE3 hash of each section, as its identity.
- **The cost is that of the first read,** in instructions more than without a check, on six graphs
  of six families: 0.9 to 4.2 % on an iteration of PageRank, 1.7 to 6.9 % on components. A second
  pass costs nothing. A search that reads few of the lists pays more, up to 49 %, and 10,000
  look-ups of a list take 1.2 to 4.3 times the instructions the first time. The degrees of a
  directed graph, which read two lists a node one by one, take up to 14 % more.
- **A block of 4 KiB is what a direct read takes,** so the check reads no byte more from the drive.
  Larger blocks save at most 0.4 % of the instructions of a full pass, and read up to 11.8 times
  the bytes for the look-ups.

The tables are in [FINDINGS.md](../FINDINGS.md#the-check-of-the-blocks): counts, exploratory.

Records: `3ee50142d:docs/adr/0042-lines.md`, `af90ff49ec6f:lab/lines/`.

**Tried and lost:**

- *Raw arrays by default, compressed only when the graph does not fit.* The figures above are
  against it.
- *A raw copy built by the planner on its own.* For scans it does not pay for itself on social
  graphs. For repeated traversals it can, but the break-even rests on speeds that the plan does
  not know (ADR 0031).
- *Blocks of 64K entries as the unit of encoding.* A stream in blocks was 2 to 5 % faster for
  PageRank on com-livejournal at one thread, no faster on orkut, and 12 to 30 % slower for
  random lists.
- *A chunk layout of the whole graph (ChunkGraph).* It repairs raw lists that are read through
  4 KiB pages. An average record of Friendster is about 157 bytes and crosses a page about 4 %
  of the time.
- *KedaGraph's codec (XOR of neighbours in Simple-8b words).* In a sorted list the XOR of two
  neighbours is never smaller than their gap, and each list wastes about half a word.
- *FrontOrder as the order of storage.* It spreads nodes that are close over partitions, which
  works against the gaps.
- *BLAKE3 for the blocks, as a tree that ends in the hash of the section.* One hash would serve
  both uses. It costs 3 to 19 % on an iteration of PageRank and 6 to 31 % on components, with
  AVX2.
- *Blocks of 16, 64 and 256 KiB.* A search on ldbc-dota-league reads 1.6, 2.9 and 3.5 times the
  bytes from the drive, and 10,000 look-ups on com-orkut 3.4, 8.3 and 11.8 times.
- *The values of all the blocks in memory.* 0.96 MB for com-orkut and 20.6 MB for com-friendster,
  4 % of its smallest budget for the degrees. In two levels it is 17 kB and 0.36 MB, for one more
  block to check in each 2 MB of data.
- *A check that is asked for.* Who has a damaged file does not know it.

Not tried: short lists coded by gaps (#1131), and other codings of long lists (#500).

## Consequences

- An index takes 10.7 bits for each node, and 32 bits more for each long list (128 in a line
  with very long ones). A graph of long lists therefore needs a larger smallest budget. A graph
  of ten nodes takes some hundred bytes more than it must.
- A file is 0.2 % longer for the values of its blocks. A reader of one list reads and checks the
  whole of its block.
- The check finds a change since the block was written. It does not find one that comes after it:
  in memory, in a mapped file that another program writes, or on the drive when a run reads the
  block a second time.
- A raw copy costs 4 bytes an entry and 8 a node of memory: 13.95 GiB on Friendster.
- "Compressed is faster than raw" is said only with its conditions: the kernel, the graph, the
  threads and the machine. BYO (PVLDB 2024) finds compressed arrays 1.23 times slower on 64
  cores with its codec. Both can be true.

## What would change it

The test compares, at the same memory budget, the default against plain arrays on the
validation matrix (ADR 0030), and says at which level: a kernel, a single list, or a query.

- Raw arrays are faster for PageRank, Leiden or point queries on graphs that fit in memory, and
  no tier of the planner closes the gap. Raw then becomes the form in memory, and compressed
  stays the form on disk.
- On the validation matrix an operation is slower on lines than on the earlier index by more than
  the noise, and no repair is found. On com-orkut the limit is 5 % for an operation and 10 % for
  a random read.
- The build of twitter-2010 needs a larger smallest budget with lines than with the earlier
  index.
- A processor without SSSE3 reads lines slower than the earlier index.
- In paired rounds of time the two hashes, or the sizes of a block, stand in another order than in
  instructions and bytes; or a check at each read from the drive costs no more than one at the
  first.

After the freeze (#273) a change of these bytes costs a user's files. Until then it costs one
more build.
