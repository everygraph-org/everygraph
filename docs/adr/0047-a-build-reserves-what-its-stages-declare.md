# ADR 0047: a build reserves what its stages declare, and a ledger of the tests holds it to that

- **Status:** proposed
- **Open:** #1226, both steps: neither is built

## Context

The memory of a build is written twice. Its stages reserve what they hold, and the plan says by
formulas of its own what they will reserve (`build/needs.rs` and `ids/build/needs.rs` of
`everygraph-ingest`). Nothing makes the two agree, and the budget does not show it when they do
not. **Only the largest stage of a plan meets the budget.** A wrong term in any other stage is
silent, until an input makes that stage the largest. The build is then refused in the middle, at a
budget that its plan admitted.

The two go apart in four ways:

1. **The plan lacks a stage** that the run comes to.
2. **A term is missing, or has a wrong size.**
3. **A term has no reservation any more.** The plan is too large, and nothing says it.
4. **The run holds two terms together, and the plan has them one after the other.** Each term is
   right, and their sum is not.

An operation has no such defect, because its holders name the purposes of their reservations and
tests compare the two ([ADR 0032](0032-operation-registry.md)). The holders of a build name none.

## Decision

**The plan of a build declares, stage by stage, which reservations each holder stands for, and a
ledger of the tests refuses a run that does anything else.** This is step A. **The plan and the run
then take the bytes of a holder from one function, a stage at a time.** This is step B. Step A does
not wait for step B.

### Step A: the tests hold the run to the declaration

1. **A holder names the purposes of its reservations,** as `Holder` does for a kernel. In one stage
   a purpose belongs to one holder. Holders between which memory moves without a new reservation
   are checked by their sum.
2. **A holder says how its bytes stand to what is held:** exactly these, at most these, more when
   there is room, or heap that no reservation counts. The last one is visible in the plan, so that
   nobody takes it for a term that was forgotten.
3. **The plan keeps its stages apart:** the five of the transposition, and the passes of the
   dictionary with the terms of each. It takes the largest to meet the budget. It does not put one
   stage in the place of another before that.
4. **The run says the name of each stage it comes to.** It is a method of `Progress` that does
   nothing by default, called about ten times in a build and four times for each set of the
   dictionary.
5. **A ledger of the tests compares the two at each peak.** It is a file of `everygraph-memtest`,
   as its `Ledger` is, and uses only `std` and the core, so the unit tests of a crate can include
   it. It refuses:
   - a stage that the plan in force does not have;
   - a purpose that no holder of the stage has, or a holder above its most;
   - at the end of a stage, an exact holder whose peak is not its bytes, and a holder that held
     nothing where it declares something;
   - a peak that an earlier plan does not hold, when that plan said that nothing was left to count;
   - a plan that asks, for a stage that is over, more than the ledger in which that stage ran.
6. **It runs on small inputs:** tables of at most a few thousand rows, dictionaries of 1 to a few
   thousand keys. The ledger of the product does not change, and a released program does nothing
   more than those calls.

The same ledger can watch the kernels: their holders have purposes, and a run already tells the
names of its phases. The two comparisons that their tests make by hand then go.

### Step B: one function for the bytes

- **The plan and the run ask the same function.** The run gives it what is there, the plan a bound
  of it: `Blocks::Each(sizes)` beside `Blocks::Any { count, bytes }` for blocks that take whole
  pages.
- **A stage is a table of terms.** Each has its purpose, its bytes and the passes in which it
  lives. The plan is the largest sum over the passes.
- **It comes to a stage when that stage is written again,** and not as a change of its own. A term
  that is repaired takes this form at once.

## Why

All figures are exploratory. The prototype is in `f3921a695:lab/1226-one-declaration/`.

### What the prototype has shown

It has every check of the list in step A but the third, whose two sides it prints. It ran on builds
from random tables of text of at most 4,000 rows, on 1 to 8 threads, with memory in blocks as they
are and in pages of 4 KiB, at the least budget, at twice that and at 1 GiB.

- **It sees a real case of each kind** in the code of `c7252a320`:

  | Kind | The case | Where it was seen |
  |---|---|---|
  | 1 | the in-lists of a directed graph are counted, and no stage has it | all 60 builds that do it, of 360 |
  | 2 | the bitmap of a set that is already built: 28 bytes counted, 8,708 held | 27 of 360 builds |
  | 3 | the blocks of text in the stage that writes the lists: heap, with no reservation | all 120 of 120 builds |
  | 4 | the write buffers of two passes of the dictionary | a dictionary of **one key of 9 bytes** |

- **The fourth case is the strongest argument.** On one key it is 63,576 bytes in a plan that has
  room for them. On 2,500,000 rows with 5,000,000 names of 100 characters, on one thread, an ingest
  is refused at the 50,742,444 bytes that its own refusal named, and then asks for 1,046,363,216,
  where 54,000,000 are enough. No random test had found it. With the buffers given back first, the
  ingest completes at 50,742,444 bytes, and no plan changes.
- **It sees what the budget cannot.** In 60 builds at their least budget, each holder was taken out
  of its stage in turn, 1,828 times. The budget changed 349 times. The ledger saw it 1,668 times:
  in every build for 39 of the 43 pairs of a stage and a holder. Two of the other four share a
  purpose with a bound, one is the heap of the third case, and one is the rows that a build keeps
  when it has room.
- **It needs the names of the stages.** A ledger that looked for any stage that holds a peak saw
  nothing in three of the five stages of the transposition, 0 of 32 builds.
- **Most terms can be compared exactly.** At the last plan of a build, 28 of the 44 pairs are what
  is held, to the byte, in every build whose plan knows their most. Three more are exact too, but
  share a purpose with a bound. 11 are bounds by design. The last two are the heap above, and the
  blocks of the stage that reads, which share their moment with the dictionary.
- **Step B gives the same numbers.** The passes of the dictionary, the part with the most defects,
  have the same sums in the new form in 20,000 random plans, and in 180,316 plans of the ingest of
  eight graphs with text identifiers: three social, a road, a citation, an R-MAT, a grid and a
  path, on 1 thread, and all but the largest on 8. The budgets named there are the same byte for
  byte, and each last one completes. The 99 tests of the dictionary and the 14 of the plans of a
  build pass.
- **Step B is not smaller:** 214 lines of code where there were 85. About 30 of them serve every
  stage. Most of the rest are the names, the purposes and the passes of 12 terms, which one sum had
  without a word.

### What it makes likely, and has not shown

- **Step A stops most of the defects of this kind.** Git and the issues have 36 defects in the
  memory of a build, listed in the pull request of this record. By reading each one, 13 are of the
  four kinds, and step A would have stopped 11 of these; three of the 11 were run, and are in the
  table above. The other 23 are of other kinds:
  - 11 were memory in no reservation. The counting allocator of the heap tests sees it, and no
    ledger does.
  - 7 were bounds that rested on the data and were too low.
  - 5 were a plan and a run that took a different decision. Step B would have stopped one of these.
- The last check of the list gave no false alarm in 486 cuts, and had no fault of its kind to find.
  The ledger on a kernel was not run.

### How others do it

- **zstd** computes the workspace of a compression with the function that its public estimate uses,
  and then asserts that what was used is not above the estimate, and not far below it. The
  workspace has phases, and an object that is reserved out of its phase fails. It is steps B and A
  together.
- **PostgreSQL** exports one function for the size of a hash table, and its planner and its
  executor both call it. When the estimate was too low, the executor can go above its memory.
- **Impala** has the least memory of a hash join in two places, with a comment that says that they
  must be kept in sync. This is the form that a build has today.
- **TensorFlow Lite** lets a kernel ask for scratch only while the plan is made. The run gets it by
  a handle.

**Tried and lost:** the ledger without the names of the stages. **Not chosen:** step B alone, which
says nothing of a stage that no plan has, nor of two terms that the run holds together.

## Consequences

- **Who adds a stage or a reservation and does not declare it gets a red test at once,** on a small
  input that names the stage, the purpose and the bytes.
- No budget changes but the wrong ones. The plan makes no more passes on the input.
- The code of the build does not get smaller. Step A adds a list of purposes to each holder, and
  removes the assertions and the tests that compare one term by hand.
- **A formula that is right on small inputs and wrong on large ones still passes step A:** the pages
  of a block above 128 KiB, the parts of a large hash function. The random builds at their least
  budget stay for these, and step B removes the second formula.
- Step A sees nothing of the memory that no reservation counts. The heap tests stay.
- An elastic holder that the run takes before one that it needs is not seen: the build is refused
  before the ledger can compare.

## What would change it

- A build is refused, at a budget that its plan admitted, for something that the ledger let pass.
  The check that would have seen it is added; if none can, that stage gets step B at once.
- The purposes of a holder change with the input, so that the lists are longer than the formulas.
  Step B then comes first, because there the purpose is beside the bytes.
- Every stage has the form of step B. The run can then reserve only through a term, and the lists
  of step A go.