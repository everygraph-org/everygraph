# The identifier dictionary: byte layout, version 1

A graph file numbers its nodes from 0 and keeps the user's identifiers in a **dictionary**, which
answers in both directions: the node of an identifier, and the identifier of a node (ADR 0008). It
has one **set** of identifiers, or one for each **type of node** (ADR 0038). Its sections have the
kind 4 and the names `ids.*` in the container (`eg-container.md` § 4).

This document is enough to **read** a dictionary. It does not say how to build the same bytes:
which solution the solver of the hash function finds and how many parts it has are properties of
the implementation (`crates/everygraph-ingest/src/ids`). A second writer only has to write
sections that a reader accepts.

All integers are little-endian, but in the normalized bytes of a key (§ 3).

## 1. Sets

**A graph without types of node** has one set. Its sections have the names of § 2, and there is no
section `ids.sets`. The node of an identifier is its id in the set.

**A graph with types of node** has the section `ids.sets`, and the sections of § 2 for each set:
those of set `K`, from 0, have the names of § 2 with `K.` after `ids.`, as `ids.0.header`,
`ids.1.keys`. So a reader that knows one set only finds no `ids.header`, and refuses the file.

`ids.sets` is 16 bytes, then 24 for each set, then the names of their types, one after the other in
the order of the sets, with nothing between them:

| Bytes | Field |
|---|---|
| 8 | the magic `EGIDSETS` |
| 4 | the version, `u32` = 1 |
| 4 | the number of sets, `u32`, from 1 to 16,384 |
| for each set: 8 | its first node, `u64` |
| 8 | its number of identifiers, `u64` |
| 8 | the length of the name of its type in bytes, `u64`, from 1 to 255 |

- The nodes of a set are consecutive: the node of an identifier is the first node of the set and
  its id in the set. The first set begins at 0, and each other where the one before ends.
- A name is UTF-8 without a control character, a `:` and a `,`: these two part a name from an
  identifier, as in `film:1`, and from another name. Names are compared byte for byte, and no two
  sets have one name.
- The number of identifiers of a set is that of its header. All of them are fewer than 2^32.
- Two sets are independent: the same identifier in two of them is two nodes, and each set has its
  own kind, column type, order and hash function.
- Each row has its first node, though the ones before it say it: an append to a graph (#111) gives
  a set more nodes after those of the last set, and may then give it a second row.
- The number of sets has its limit from the table of contents of the file, which is 16 MiB at the
  most (`eg-container.md` § 7). A set has eight sections at the most, of about 100 bytes each in
  that table, so 16,384 sets leave a fifth of it for the rest of the graph. Each set also takes a
  block of 4 KiB of the file for each of its sections, however few its nodes are, and a reader looks
  for an identifier without a type in every set.

A reader refuses an `ids.sets` that breaks one of these rules, and one of another size. Its first
16 bytes say how many sets it has, `s`, so how long it may be: `16 + 24 · s` bytes, and `255 · s` more
at the most, 4,571,152 bytes for the most sets. A reader looks at this before it reads the rest.

## 2. The sections of a set

`n` is the number of keys of the set, `w` the width of a key of a kind with one width.

| Section | Present | Content |
|---|---|---|
| `ids.header` | always | 64 bytes, below |
| `ids.parts` | hashed | one row for each part: `slot_base, n, slots, bucket_base, buckets, remap_base, seed, 0`, eight `u32` |
| `ids.pilots` | hashed | one byte for each bucket, parts one after the other |
| `ids.remap` | hashed | for each part, `slots − n` `u32` slots of the part, each below its `n` |
| `ids.dense` | dense | a bitmap of the keys: `u64` words, bit `k % 64` of word `k / 64` for key `k` |
| `ids.slot_to_id` | hashed | `n` `u32`: the id of the key in each slot |
| `ids.keys` | hashed | the normalized keys (§ 3) in the order of their ids: `w · n` bytes, or end to end |
| `ids.key_offsets` | hashed, no one width | `n + 1` `u64` offsets into `ids.keys`, from 0 to its length |
| `ids.order` | hashed, renumbered | `n` `u32`: the graph position of each id |
| `ids.rank_to_id`, `ids.id_to_rank` | dense, renumbered | `n` `u32` each: the id of each rank, and back; the rank is the graph position |

The header:

| Bytes | Field |
|---|---|
| 8 | the magic `EGIDDICT` |
| 4 | the version, `u32` = 1 |
| 4 | the kind of the keys: `1 0 0 0` integers; `2 p d 0` hexadecimal of `d` digits (1 to 128), `p` = 1 with a prefix; `3 0 0 0` UUIDs; `4 w 0 0` base58 of `w` decoded bytes (1 to 64); `5 w 0 0` binary of `w` bytes (1 to 64); `6 0 0 0` bytes |
| 2 | the type of the input's column: `1 b` signed integers of `b` bits, `2 b` unsigned (`b` is 8, 16, 32 or 64), `3 0` UTF-8 text, `4 0` binary, `5 w` binary of `w` bytes |
| 1 | the order of the ids: 1 by first appearance in the input, 2 by key |
| 1 | the layout: 1 |
| 1 | the form: 1 **hashed**, 2 **dense** |
| 1 | 1 when the set was renumbered, else 0 |
| 2 | zeros |
| 8 | `n`, `u64`, below 2^32 |
| 8 | the seed of the hash, `u64` |
| 4 | `part_bits`, `u32`, at most 16 |
| 4 | the number of parts, `u32`: `2^part_bits`, or 0 when dense |
| 16 | of a set of bytes (kind 6) from a column of UTF-8 text, the forms whose keys are in lowercase (§ 3): at most four, each as the kind `2 p d 0` or `3 0 0 0`, then zeros; else zeros |

**The graph position** of an id is its place in the order that the header names. It is the id,
until a set is renumbered (#179), which gives the keys other ids and keeps their positions. A set is
renumbered in itself: the position of a node of the graph is the first node of its set and the
position of its id.

**Dense.** Integer keys in the order of the keys, whose largest `m` has `m + 1 ≤ 64 · n`. The key
`k` is counted from the zero of the column: 0, also for signed integers, of which none is negative.
The rank of a key is the number of bits set before its own, and its id where the set was not
renumbered.

A reader refuses a set with a section that its header does not name, without one that it names, or
of another size; an unknown code or version; a kind that the column cannot have (integers are of
integers or text, binary of `w` bytes of a column of that width, bytes of text or binary, the others
of text); a dense form of other keys than integers in their order; a byte that is not zero where the
header has zeros; an id, a slot or a rank that is not below `n`; and two consecutive offsets that
decrease or are more than 65,536 apart. `ids.slot_to_id` may still be wrong within these bounds: a
look-up compares the key, and finds nothing. So may the number of digits, or the forms in lowercase:
the name of a key is then one that no look-up finds. `everygraph verify --deep` looks up the name of
every id.

## 3. Keys

A key is **normalized** before it is hashed, stored and compared:

- an integer: 8 bytes, big-endian, of the value of an unsigned column or of decimal text, or of the
  value with its sign bit flipped of a signed column, so that the order of the bytes is that of the
  numbers;
- hexadecimal: its digits as bytes after the prefix, `0x` or `0X`. An odd number of digits leaves
  the high half of the first byte zero. It is given back in lowercase, with `0x` where `p` is 1;
- a UUID: the 16 bytes of its 32 digits. It is given back in lowercase, with its hyphens;
- base58, of the Bitcoin alphabet: the decoded bytes, one zero byte for each `1` at the start;
- binary and bytes: the bytes as they are, 65,536 at the most. A text of one of the forms that the
  header has at its end is in lowercase: a form is there when every identifier of one column of the
  input had it, beside another column with other identifiers.

So a look-up of a hexadecimal key or a UUID is in any case, and one of a text in one of these forms.

## 4. The hash function of a hashed set

The hash of a key is the XXH3-128 of its normalized bytes with the seed of the header: `hi` is its
upper 64 bits, `lo` its lower. The arithmetic is on `u64` and wraps. `mul_hi(a, b)` is the upper 64
bits of the product of 128 bits. `mix` is the finalizer of splitmix64: `z ^= z >> 30;
z *= 0xBF58476D1CE4E5B9; z ^= z >> 27; z *= 0x94D049BB133111EB; z ^= z >> 31`.

The function is PtrHash (Groot Koerkamp, 2025) with independent parts:

- the part `q` is the top `part_bits` bits of `hi`, 0 when `part_bits` is 0;
- its bucket is `mul_hi(skew(mix(hi ^ seed_q · 0xD6E8FEB86659FD93)), buckets_q)`, where
  `skew(x) = mul_hi(mul_hi(x, x), (x >> 1) | 2^63) / 256 · 255 + x / 256`;
- its slot is `mul_hi((lo ^ mix(pilot | seed_q << 8)) · 0x9E3779B97F4A7C15, slots_q)`, where `pilot`
  is the byte of the bucket in `ids.pilots`, at `bucket_base_q + bucket`;
- a slot `s ≥ n_q` becomes the one at `remap_base_q + s − n_q` of `ids.remap`;
- the slot in the set is `slot_base_q + s`.

A part of `n` keys has `n + ⌈n / 100⌉` slots and `⌈2n / 7⌉` buckets, at least one; an empty part has
none of both. The bases are the sums of the parts before.

**A look-up** normalizes the key, finds its slot, reads the id there in `ids.slot_to_id`, and
compares the key of that id in `ids.keys` with it: any other key has a slot too.
