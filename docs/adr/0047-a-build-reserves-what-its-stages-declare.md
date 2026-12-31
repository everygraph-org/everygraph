# ADR 0047: a stage of a build is a table of terms, and the run holds memory only through them

- **Status:** proposed
- **Open:** #1226: no stage has this form yet

## Context

The memory of a build is written twice. Its stages reserve what they hold, and the plan says by
formulas of its own what they will reserve. Nothing makes the two agree, and the budget does not
show it when they do not: **only the largest stage of a plan meets the budget.** A wrong term in any
other stage is silent, until an input makes that stage the largest. The build is then refused in the
middle, at a budget that its plan admitted.

Git and the issues have 36 such defects:

| | The kind | Defects |
|---|---|---|
| 1 | the plan lacks a part of the run | 3 |
| 2 | a term is missing, or has a wrong size | 6 |
| 3 | a term that nothing reserves any more: the plan asks too much | 2 |
| 4 | the run holds two terms together, and the plan has them one after the other | 2 |
| 5 | memory that is in no reservation | 11 |
| 6 | a bound that rests on the data, too low | 7 |
| 7 | the plan and the run take a different decision | 5 |

An operation declares its memory once, as holders that the plan and the tests read ([ADR
0032](0032-operation-registry.md)). A build does not.

## Decision

**A stage is one table of terms. The plan is the most that the table takes in one pass, and the run
holds memory only through a term of the table.**

This is the table of the passes that make the hash function of a dictionary, with five of its ten
terms:

```rust
stage! {
    enum Pass {
        Read = "keys read", Merge = "samples merged", Solve = "units solved",
        Sort = "keys sorted", Place = "ids placed",
    }

    enum Held(of: &Passes<'_>, [buckets, between, ranges, range_keys]: [u64; 4]) {
        Workers = "id dictionary distinct keys", Read..=Merge => elastic(SKETCHED_BASE);
        Sample = "id dictionary sample", Merge..=Place => exactly(of.sample_bytes());
        Merged = "samples being merged", Merge..=Merge => at_most(of.merged());
        Buckets = "bucket buffers", Solve..=Solve => exactly(buffers(buckets));
        Function = "id dictionary hash function", Solve.. => at_most(of.function()),
            Solve..=Solve => elastic(of.unit(buckets));
    }
}
```

### The table

1. **A term has a name and rows.** A row says in which passes the term holds how many bytes. The
   name is for messages only: no list of names is compared with another.
2. **A row says its least and its most.** The plan adds up the least. The least of a row is what
   the plan counts for it, b in each of the four kinds, and not the fewest bytes that are held.

   | | The plan counts | The run holds |
   |---|---|---|
   | `exactly(b)` | b | b |
   | `at_most(b)` | b | b or less |
   | `elastic(b)`, `.up_to(m)` | b | b is enough; with more room it takes more, up to m |
   | `unreserved(b)` | b | nothing: heap that no reservation counts, or room that is kept free |

3. **Two parts of a run that are never held together are two passes.** So the plan is the largest of
   what is there at one time.
4. **Memory that goes from one term to another is one term with two rows.** In the table above a
   unit of keys becomes a part of the hash function.
5. **A term counts its own pages:** its bytes are those that the reservation rounds to. A stage has
   no count of arrays beside its table.
6. **A stage inside another is a term of it,** with the least of its own table as the bytes.
7. **How a row stands belongs to the plan in force.** Bytes that follow a count are exact when the
   count is made, and a bound in each plan before that.

### The run

- **A stage is opened in the memory of the build, and gives a `Memory` for each term:**
  `held.at(Held::Sample)`. The functions of a stage get the stage, and not the memory of the build:
  a reservation that names no term does not compile.
- **Code that reserves under names of its own gets the memory of a term.** So `everygraph-format`,
  which knows nothing of a build, is inside the table.
- **The run says each pass that begins:** `held.enter(Pass::Solve)`.
- **In a release build the memory of each term is that of the build itself.** `at` is six machine
  instructions with no lock and no branch; `enter` is one call of an empty function. Threads share
  no more than they do today.

### The tests

A ledger of the tests gives each term a memory of its own. The plan's side tells it the table in
force, and the run does not, so that the two cannot agree by mistake. It refuses:

- a term that holds more than its most, or anything in a pass where it has no row;
- a term that is said exactly and holds less;
- a term that is still held when its passes have ended;
- memory that is held beside every term.

**Each small input is built three times:** in its least budget, in an ample one, and **with each
pass in exactly the room that its rows add up to.** The third is the check of the least: a build in
its least budget meets the least of its largest pass, and of no other. **Each term must have been
held at least once in every pass of its rows:** the test names a term that no input meets, and a
pass that a term has left already.

### Certain and likely

**This is the rule for the memory;** the disk has one of its own, below. A table is a function of
facts: the rows, the keys, the lengths of the lists. Its sum is as good as they are, so a sum has
one of two types:

- **Certain:** it asks the passes up to the next count, and the rows that were read prove every fact
  that these need: after a pass over all of them, their count; before it, the least that the sample
  shows. **Only this may refuse.** An `at_most` row is still a bound in it, so a smaller budget may
  do, and the refusal says so.
- **Likely:** a sample or a bound stands for a count that is still ahead. It is printed, it may
  warn, and it chooses the threads. It refuses nothing.

This is the middle band of [ADR 0031](0031-planner-v2.md): between the two figures, the run goes to
its checkpoint. A build does not keep it today where it reads identifiers ("Why").

The two are not two columns of a table: the same table is asked twice. A row says how its bytes
stand to what is held, and not how sure the facts are.

**For the disk a bound refuses nothing.** Its rule is P-5 of `docs/ux-contract.md`. The two differ
in what has to fit:

| | The memory | The disk |
|---|---|---|
| What has to fit | what the build reserves, and it reserves its bound: of an `at_most(b)`, all of b | what is written, and no more |
| What a row adds to the sum that refuses | its least, which is what the plan counts: of an `at_most(b)`, all of b | the fewest bytes that are surely written, and nothing for what a buffer may hold |
| What refuses before the read | the least that the sample shows | the same: the fewest bytes of its rows |

So a row of a file needs a third figure, beside its least and its most: the fewest bytes that are
surely written. No row has it yet, and the stage of the files adds it. Without it the lists of a
graph are a row `at_most(b)` at the cut, a graph of near neighbours takes much less than b, and its
ingest is refused on a disk that has room.

### What it covers

Every stage: the rows, the dictionary, the transposition, the lists finished, the readers of text
and of Parquet. **The files of the scratch and of the graph are two more tables with the same
passes,** and each figure of the disk is the most that the two add up to in one pass. `--explain`
prints the tables. The formulas that said it a second time go with each stage.

It needs two methods of `MemoryAccountant` in `everygraph-core`, both with a default that does
nothing: `open(terms)` and `enter(pass)`. Beside `Budget` the trait has 13 implementations in six
crates, 12 of them in tests and benches, and none changes.

## Why

All figures are exploratory. The prototype is in `de155913c:lab/1226-one-declaration/`: the passes
of the dictionary (10 terms, 5 passes), and a build from the read of its rows to its identity,
without the in-adjacency (20 terms, 11 passes). Inputs are random tables of text of at most 4,000
rows, on 1 to 8 threads, on hosts that round blocks to pages of 4 KiB and on hosts that do not.

### What the prototype has shown

- **The tables say what the formulas of today say.** The sums of the dictionary are equal in 20,000
  random plans. Those of a build are equal in 13,500,000 plans and on the corpus (seven graphs, on 1
  and 8 threads, with the same budgets to the byte), but for the pages: a stage counted some for
  blocks that another term has in full.
- **They say nothing false.** 60 inputs on two kinds of host, each in its least budget, in exactly
  the room of each pass, at twice the least and at 1 GiB: 480 builds, and each completes. The ledger
  reports one thing, in each of the 80 builds that have it: the in-lists of a directed graph were
  counted, and no plan of `c7252a320` had it.
- **It finds each of the first four kinds in the code of `c7252a320`.** The prototype has the
  bitmaps and the buffers repaired; the counts are with the bytes and the order of that commit put
  back:

  | Kind | The case | Seen |
  |---|---|---|
  | 1 | the in-lists counted | in every build that counts them |
  | 2 | the bitmap of a set already built: 28 bytes counted, 8,708 held | in the room of the pass, 7 of 60 inputs. **It makes a wrong budget,** see below |
  | 2 | a bitmap being made: its window of 256 KiB and its buffer of 64 KiB are counted nowhere | in the room of the pass, 17 of 60 inputs. **Nobody knew it:** no budget is wrong, because the read before it holds more |
  | 2 | the mapped rows: "exactly 0" in the plan before the count, and kept when there is room | the row is elastic |
  | 3 | the index, the bucket directory, the buffers of the lists, the dictionary and the digests: counted in later passes than the last that holds them | the check of the terms that are never held. **Nobody knew it** |
  | 4 | the write buffers of two passes of the dictionary | on **one key of 9 bytes** |

- **The bitmap makes a wrong budget in `dev`,** which nobody had seen. 400,000 rows of integers over
  100,000 nodes and 8 types, blocks of 1 MiB, one thread, on `d1ed2086d` with no change: the build
  is refused in the middle at the 26,273,761 bytes that its own refusal named, 15,046 short. So it
  is with four more of seven such inputs, the worst 150,308 bytes short. A caller of the library
  meets it. Eight tables of this kind completed on the command line, which does not say that it
  cannot happen there. The room of a pass shows the same term on tables of at most 4,000 rows.
- **The fourth kind is the strongest argument.** On one key it is 65,536 bytes that no row of that
  pass has. On 2,500,000 rows with 5,000,000 names of 100 characters, on one thread, an ingest is
  refused at the 50,742,444 bytes that its own refusal named, and then asks for 1,046,363,216. No
  random test had found it.
- **The check of the least sees what no other does.** With 1 MiB more in the memory of the
  dictionary the ledger is silent, for the row takes what is free; in exactly its room the build is
  refused, for 43 of 60 inputs. Half of the least of the dictionary, while the keys are read, is
  refused there for 60 of 60.
- **A refusal has to rest on what is certain, with the keys of all types counted.** Today the plan
  that is made each time that the identifiers of one type are read refuses for the whole build. Two
  of its facts are not counted: the lists, and the types ahead. The trial took each away. 23 types
  of node, directed with its in-adjacency, one thread; the refusals, and the last budget, in which
  the build completes but where the table says that it fails:

  | Rows, nodes, blocks | Identifiers | Today | All types counted | Only the certain refuses | **Both** |
  |---|---|---|---|---|---|
  | 40,000, 4,000, 64 KiB | text | 16, 20,993,017 | 1, 20,996,670 | 0, 20,940,100 | **0, 20,940,100** |
  | | integers | 17, 20,893,651 | 1, 21,050,988 | 1, 20,893,651 | **1, 20,893,651** |
  | 1,000,000, 100,000, 1 MiB | text | 23, 32,665,115 | 1, 33,172,976 | 23, 32,665,115 | **1, 33,172,976** |
  | | integers | 23, **fails** at 30,529,958 | 1, 30,649,899 | 23, 30,620,225 | **1, 30,649,899** |

  In the small table of text each of today's refusals was for nothing. In the large one the
  dictionary decides: the rule alone changes nothing there, and the count leaves one refusal, at
  most 1.6 % above a budget that works, for a set that is not built counts with a bound. What the
  two cost: a budget too small for the lists is refused at the cut, one pass over the rows later,
  and the first pass holds a sketch for each type.
- **A right term can raise a refusal that rests on a bound.** With the bitmaps repaired and nothing
  else, 64 types of integers in the small table are refused 64 times, up to 21,560,325 bytes, 1.3 %
  above a budget that works: the wrong term had hidden a bound.
- **The compiler refuses a reservation without a term:** a stage has no method that reserves, its
  memory is private, and a name that is no term is a wrong type.

### The forms that were tried

Each says the passes of the dictionary, with the same sums. The sizes themselves are 66 lines more
in each.

| | Lines | What an author writes to add a term | What the compiler lets pass |
|---|---|---|---|
| 1. constants for the names, and a list of rows | 31 | a constant, a row, the length of the list | a reservation under a name that no row has |
| 2. an enum of the terms, and a `match` for the rows | 38 | a variant with its name, an arm | code that reserves under names of its own |
| 3. one table: a macro makes the enum and the rows | 20 | **one line** | the same |
| **4. the third, and each term gives a memory** | **20** | **one line** | memory that is taken outside of the stage; the ledger sees it |

- **The dictionary is 86 lines, where it was 85.** Shared by every stage, once: 162 lines, and 261
  of the tests.
- **A stage of another kind has the same form, with no special case.** The build has rows of all
  four kinds and a stage inside a stage: 96 lines, where 103 lines only put the stages together
  before.
- **Lost: lists of names,** one for each term, that a ledger compares with the names of the
  reservations. `everygraph-format` reserves under names that no list has, two terms with one name
  are checked by their sum alone, and nothing checks the least.
- **Lost: a limit for each stage, without terms.** Of 1,828 terms taken out of a plan it sees 872,
  and the lists of names 1,668.

### What it makes likely, and has not shown

- **The transposition, the readers and the files fit the form.** The prototype has none of them, nor
  a scratch that is held in memory.
- **It stops the 13 defects of the first four kinds:** three were run, the others are judged by
  reading.
- **Some budgets get smaller,** by what the plan counts after it is given back.

### What the form does not stop

- **A wrong function that the plan and the run both read.** The two agree, and both are wrong. The
  heap tests stay for this, and for all memory that no reservation counts (kind 5).
- **Different facts or another decision in the plan and in the run** (kind 7), and **a bound that is
  too low** (kind 6): seen only when a small input meets them.
- **A condition that no small input meets:** a term above 10,000 items is not seen on 4,000 rows. So
  the hosts of the tests round blocks from 1 KiB on, and not from 128 KiB: the pages of the item
  counts are seen on 58 of 60 inputs, and on none where only large blocks have pages.
- **A bound that is too high.** The test prints how near each comes to what is held, and refuses
  nothing.
- **More memory inside a bound that has room for it.** 64 KiB more in the buffers of the lists is
  not seen: the plan has 1 MiB there for a reader that these inputs do not need. The budget is
  right.
- **The pages of a `SegVec`,** which reserves its bytes and not its pages. The table says them in a
  row of `unreserved`, so that they can be read there, and no ledger can check it.

### How others do it

- **Apache Arrow and Drill** give each operator an allocator of its own, with a name, what it has at
  the least and a limit, and it is an error to close one with memory still out. **Velox** and
  **Impala** have a tree of pools with a name and a limit for each operator. In all four the tree is
  in the product, because queries share a machine. Here it is in the tests only: a build has one
  plan and one budget.
- **zstd** computes the workspace of a compression with the function that its public estimate uses,
  and asserts that what was used is not above the estimate, and not far below.
- **PostgreSQL** has one function for the size of a hash table, which its planner and its executor
  call.
- **Impala** has the least memory of a hash join in two places, with a comment that they must be
  kept in sync. This is the form that a build has today.

## Consequences

- **Who adds memory to a stage writes one line, and the plan follows.** Who forgets it gets an error
  of the compiler, or a red test on a small input that names the pass, the term and the bytes.
- The passes of a build are finer than its stages of today: 11 where the plan had 4. What a person
  sees keeps its names.
- No budget changes but one that is wrong, one that counts what was given back, or one that a bound
  refused.
- **A stage is written in this form whole,** and its old formula goes in the same change. A stage
  that is not there yet gives its bytes to the plan as today: the seam is one number for each pass.
- The asserts and the tests that compare one term by hand go. The random builds at their least
  budget stay, for the sizes that small inputs do not reach.
- The same ledger can watch the kernels, whose holders have names already.

### The first pull request

**It takes the dictionary,** all that builds a set in `everygraph-ingest`, `ids/build/`: 15 of the
36 defects are there, and the plan takes two numbers from it, so no other stage has to change with
it. What it has to do, with the prototype as the text to start from:

1. **The form in `everygraph-core`,** as `memory/stage.rs`: what stands between the `count:` marks
   of the prototype's `stage.rs`, and the two methods of `MemoryAccountant`. The rest of that file
   is for trials. With these changes the 162 lines are 152:
   - `unreserved`, `up_to` and `of_bounds` stay out: no term of the dictionary uses them. They come
     with the rows, the first stage that needs them.
   - The passes of a row are `A..=B` or `A..`, and no other range compiles: `Row::new` takes them by
     a trait that these two alone have. The prototype takes `A..B` too, and counts B in it.
   - `Handle` and the parameter `M` go: a stage holds a `Memory`.
2. **The ledger of the tests,** as `src/terms.rs` of `everygraph-memtest`, whose `ledger.rs` is
   another one: with one function that runs a stage three times and names each term that is never
   held. It uses `std` and `everygraph_core` alone, so that the unit tests of `ids/build/` include
   the file by its path, as the heap tests of other crates do with `ledger.rs`: the table is private
   there, and `everygraph-ingest` does not depend on `everygraph-memtest`. The test makes the table
   and tells it to the ledger; the run does neither.
3. **`build_set` takes a `Memory`,** and what it calls with it. The build and `everygraph-memtest`
   have one. The tests of `everygraph-ingest` and of `everygraph-cli`, and the fuzz crate of
   `everygraph-ingest`, make one of their budget.
4. **The hashed form:** the ten terms of `de155913c:lab/1226-one-declaration/forms/table.rs`, with
   the sizes of its `mod.rs` that the plan and the run both ask. `Passes::held` goes, and the search
   of the least room asks the table. `phases.rs` says each pass as it begins, as in the prototype;
   its `fault` marks stay behind.
5. **The bitmap form:** a table of its own, and `bitmap_least` goes. Its passes are the read (the
   set that fills, and what each worker holds), the check of the sample (the set, and the window of
   256 KiB), the copy (the settled set, and its rank bitmap) and the write (the rank bitmap, and the
   buffer of 64 KiB). The window and the buffer are in no formula of today. A set that is given up
   for the hashed form is a term of that form while its keys are read again.
6. **The seam:** `Working::collecting` is what the table holds in its first pass, and
   `Working::building` the most of the others. The plan of the build reads these two, as today.
7. **The tests:** 1 to 4,000 keys of 9 to 3,000 bytes, integers in one container and in many, on one
   thread and on four. Each of these faults must be red: a row left out, a row of half its bytes, a
   reservation twice, a term kept for one pass more, a pass that is not said, 1 MiB more in the
   memory of a term.
8. **What must not change:** every budget that an ingest names, on the graphs of the table in #1234,
   on its seven tables of integers with types (those graphs were read as text and have no bitmap,
   point 5), and in `the_budgets_a_build_names_complete_where_each_part_of_it_decides`. The budgets
   of the tables of integers are those after the repair of the wrong budget.

**The buffers of the units are given back before those of the order buckets are taken,** as `dev`
does it. In the other order the table is right and the run is refused, on one key of 9 bytes.

**The wrong budget is repaired before it, in a pull request of its own,** which needs no table: the
bytes of a set that is built come from its reservation (`Known::kept`), and while the identifiers
are read only what is counted refuses. The two go together, for the first alone names budgets that
are too high, as measured above.

### The order after it

2. **The rows and the out-adjacency** as one table, from the read to the identity. In the same
   change the first pass over the rows counts the keys of every type, so that their dictionaries
   refuse a build once, and not once for each type. The count is the sketch that a dictionary has
   today, 41,392 bytes for each type, and a term: exact up to 4,096 keys, and a bound above.
3. **The transposition,** with the count of the in-lists.
4. **The readers** of text and of Parquet.
5. **The files,** as two tables, whose rows say the fewest bytes that are surely written too (P-5).

Each is final for its stages, and removes their formulas. A stage that is not there yet gives the
plan its bytes as today.

## What would change it

- A build is refused at a budget that its plan admitted, for something that the ledger let pass, and
  no check of a table could have seen it.
- A stage needs a row whose passes are known only while it runs.
- The rows of a stage get longer than the formulas they replace.
