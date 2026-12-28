# Floating point and random numbers: the rules of a repeatable result, version 1

The same question has the same answer: the same bits on every supported platform, with any
number of threads, within any budget (ADR 0014). This document holds the rules, R1 to R15,
that the code follows to keep that promise. The code cites them by number.
`everygraph_core::math`, `everygraph_core::ExactSum` and `everygraph_core::rng` implement
what a kernel needs.

The version of this list is `everygraph_core::math::NUMERICS`, 1. A change of the pinned
`libm`, of the generator or of a rule that changes a result needs a new version. No file
records it yet (#451).

Not every rule has a tool that checks it. A rule marked **review** is one that only a person
who reads the code can hold.

## 1. Arithmetic

- **R1. Exact operations only.** Arithmetic that a result depends on uses `+ − × ÷ %`,
  `sqrt`, an explicit `mul_add`, `as` casts and comparisons. Rust defines each of them as the
  exact IEEE 754 operation (RFC 3514), so they give the same bits everywhere. `rustc` never
  contracts `a*b + c` into one fused operation and never reorders a sum, at any optimization
  level. A fused operation exists only where the source says `mul_add`.
- **R2. No transcendental function of the standard library.** `sin`, `cos`, `exp`, `ln`,
  `powf`, `powi`, `cbrt`, `hypot` and their relatives, on `f64` and `f32`, call the maths
  library of the platform, and those libraries return different bits. Use
  `everygraph_core::math` and add a missing function there. Write `x * x` for `powi(2)`, and
  precompute a constant such as `0.1^i`. The `pow` of the crate `libm` is refused too: it
  comes from FreeBSD's `e_pow.c`, whose error reaches 636 units in the last place. Clippy
  checks this rule (`tools/lints.toml`, the list `numerics`).
- **R3. No relaxed arithmetic** (review). No `mul_add_relaxed`, no `algebraic_*` method, no
  fast-math intrinsic, no approximate or fused `std::arch` intrinsic in float code. The CPU
  that runs the code chooses neither the algorithm of a float computation nor its number of
  lanes. Integer code may choose by CPU, as the decoder of the adjacency does, because its
  result is exact on every path.

## 2. Sums

- **R4. A fixed order.** The tree of every float reduction is a function of the data and of
  constants in the source. It never depends on the thread count, the chunk size, the budget,
  the regime or the storage format. The edge-map framework reduces no float through its blocks.
  The sum of a node over its list runs in one call, starts from +0.0 and has the lanes that the
  source fixes; a sum over many nodes is exact (R6).
- **R5. No float whose order depends on the schedule.** A sum that several threads update as
  they arrive holds integers or fixed-point numbers. Community detection turns a weight `w`
  into `round(w · 2^s)` (`graph-semantics.md` § 5.5).
- **R6. A global scalar is an exact sum.** A total weight, a modularity, a residual or the
  rank of the nodes with no out-link goes through `ExactSum`. It holds 68 signed digits of
  32 bits, the first of weight 2^-1074, and carries at least every 2^30 additions. Parts
  merge in any order. The value is the exact sum, rounded once to the nearest `f64`, ties to
  even. An exact zero is +0.0. An infinity gives an infinity of its sign; infinities of both
  signs, or a NaN, give the canonical NaN (R10).
- **R7. No `Iterator::sum` or `product` on floats** (review). The sum of the standard library
  starts from −0.0, so an empty sum is −0.0. `math::sum` starts from +0.0. Where two values
  can be NaN, or zeros of both signs, compare with `total_cmp`: `f64::max` may return either.

## 3. Order and random numbers

- **R8. No random hash order in a result** (review). The iteration order of a map with a
  random seed never reaches a result. Sort first, or use a structure with a defined order.
  `deny.toml` refuses the crates that seed hash tables, except below the third-party crates
  that it names.
- **R9. One generator, keyed by what a draw is for.** Every random number is
  `everygraph_core::rng::draw(seed, purpose, counter)`, a pure function: Philox4×32-10 with
  - the key `seed XOR (tag · 0x9E3779B97F4A7C15)`, the product modulo 2^64, where `tag` is the
    four ASCII bytes of the purpose read as a little-endian `u32`; the low 32 bits of the key
    are its first word;
  - the counter `[entity, level, round, draw]`, four `u32` words, unused ones 0; a 64-bit
    entity takes words 0 and 1, the low word first;
  - the result `word 0 + 2^32 · word 1` of the block.

  Every purpose is a constant of `Purpose`, with what its counter holds; no two are equal. A
  thread, a chunk, a budget, a regime, a position in a buffer or a count of earlier draws
  never enters the key. `unit_f64` gives `(bits >> 11) · 2^-53` and `below` gives
  `⌊bits · n / 2^64⌋`; both work on `u64`, never on `usize`. The distributions of `rand` are
  not used: they may change with its version. Clippy and `deny.toml` refuse the generators of
  `rand`, `getrandom` and `fastrand`.

## 4. Values and platforms

- **R10. One NaN and one zero.** Every value that is written, stored in a derived section or
  hashed goes through `math::canonical` or `canonical_f32`. A NaN becomes the quiet NaN with
  no payload (`0x7FF8000000000000`, `0x7FC00000`) and −0.0 becomes +0.0.
- **R11. Supported platforms:** x86-64 with any target CPU, aarch64, i686 with SSE2, and
  wasm32 without relaxed SIMD. Nothing in the code stops a build for another one.
- **R12. The floating-point mode of the host is not checked.** A foreign host, such as a
  Python process, can switch the processor to flush subnormal numbers to zero. The results
  are then outside the promise. The check at the entry of a call is not built (#54).
- **R13. Text and back without loss.** A float is read with `str::parse`, which rounds
  correctly, and written with the shortest text that reads back to the same bits (`{}`). A key
  or a provenance value never holds a float with a fixed number of digits.
- **R14. One pinned `libm`.** `everygraph-core` takes the crate `libm` with `=`, at the version
  that `math::LIBM_VERSION` names, 0.2.16. It is compiled from one source for every platform.
  It is not correctly rounded: equal bits need one implementation, not the most accurate one.

## 5. Tests

- **R15.** The tests that hold the rules:
  - **(a)** every result has one hash over thread counts 1, 2, 3, 8 and 32, two chunkings,
    every source and several budgets, on graphs whose weights are spread evenly in the
    logarithm from 2^-20 to 2^21: with such weights a float sum depends on its order
    (`crates/everygraph-determinism`);
  - **(b)** order probes show the tree of a reduction and compare it with the one of the code
    (`everygraph_kernels::edge_map`, "Reduction blocks")
    (`order_probes_reveal_the_specified_summation_tree`, same crate);
  - **(c)** each function of `math`, `sqrt`, `mul_add` and `ExactSum` gives one digest over
    100,000 inputs on x86-64, i686, aarch64, macOS, Windows and wasm32
    (`crates/everygraph-core/tests/all/numerics_golden.rs`, `tools/check_wasm_toy.py`);
  - **(d)** the generator gives the published vectors of Philox, and one digest over 100,000
    draws on the same platforms;
  - **(e)** a whole algorithm gives one hash natively and on wasm32: not built (#54).

`docs/checks.md`, "The numerics rule", says which check runs when.
