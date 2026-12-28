// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The SIMD kernels — SSSE3 on x86 and x86-64, NEON on AArch64, `simd128` on wasm32 — and
//! [`Decoder`], the only way to reach them.
//!
//! **Why safe code is not enough.** Stream VByte decodes four words with one byte shuffle, which
//! only SIMD instructions provide; so are four entries of a short list read, and the node bytes
//! of a line added up. The shuffle and the prefix sum fused into the same loop are what made the
//! format faster than raw arrays on scans in the lab (FINDINGS § C and § M1-13, "Decoder").
//! Loads and stores of SIMD registers, and calls of functions compiled for a CPU feature, are
//! `unsafe`.
//!
//! **What keeps it sound.**
//! - The value of a SIMD kernel can only be made after its CPU feature was detected at run time
//!   (x86-64, AArch64) or when the feature is enabled at compile time (wasm32); every `unsafe`
//!   call of a feature function goes through one.
//! - In a record, every 16-byte load is preceded, in the loop condition, by the check that 16
//!   bytes remain in the slice; every 16-byte store by the check that four words remain in the
//!   output (`simd_groups`). What is left over goes through the scalar [`svb::tail`].
//! - A run of short lists is read so only when the data and the output are longer than its lists
//!   by what a last load and a last store may pass them (`shorts_with`); else [`short::read`]
//!   reads it.
//! - Each kernel returns exactly what [`Scalar`] returns on the same input, valid or not (the
//!   tests of `short`, `tests/adjacency`, and the fuzz target).
//!
//! A kernel may write past the entries that it was asked for, up to the end of a group of four
//! (never past `out`), when `out` is long enough; callers pass that slack when they have it, so
//! that the last group needs no scalar loop (the lab's "pad" decoder).
//!
//! One loop for the records, [`groups_from`], and one for the short lists, [`shorts_with`],
//! serve every instruction set; each provides the primitives of [`Lanes`]. The loops are
//! `#[inline(always)]` and the primitives are small, so both are inlined into the function that
//! [`with_kernel`] compiles for the feature (checked in the disassembly: no call per list).
//!
//! **Miri test.** `crates/everygraph-format/tests/adjacency` under Miri, with the scalar decoder and
//! then with SSSE3 compiled in (`ci.yml`'s sanitizers job). NEON runs natively on the arm64
//! runner of `ci.yml`'s platforms job, and `simd128` in Node by `tools/check_wasm_codec.py`.
#![allow(unsafe_code)]
#![cfg_attr(
    not(any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "aarch64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )),
    allow(dead_code, reason = "no SIMD decoder on this target")
)]

use everygraph_core::widen;

use super::short::{self, Before, LINE, PAST_SHORT, Read, SHORT, SHORT_BYTES};
use super::svb::{self, Corrupt};

/// Which decoder runs. All of them return the same bytes; the SIMD ones are
/// faster. A SIMD decoder can only be obtained where it can run: through
/// [`best`](Self::best) or [`available`](Self::available), which detect the CPU's
/// features at run time on x86 and x86-64 (SSSE3) and on AArch64 (NEON); on wasm32 the
/// `simd128` decoder exists when the crate is compiled with that target feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoder(pub(super) Kind);

/// The kernel of a [`Decoder`]. A value of a SIMD one exists only where its CPU feature was
/// detected, or is enabled at compile time: what it calls relies on that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Scalar,
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    Ssse3(x86::Ssse3),
    #[cfg(target_arch = "aarch64")]
    Neon(neon::Neon),
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    Simd128(wasm::Simd128),
}

impl Decoder {
    /// The scalar decoder, the reference for the others. Runs everywhere.
    pub const SCALAR: Self = Self(Kind::Scalar);

    /// The fastest decoder this machine can run.
    #[must_use]
    pub fn best() -> Self {
        Self::available().pop().unwrap_or(Self::SCALAR)
    }

    /// Every decoder this machine can run, the scalar one first.
    #[must_use]
    pub fn available() -> Vec<Self> {
        #[allow(unused_mut, reason = "only targets with a SIMD decoder push")]
        let mut all = vec![Self::SCALAR];
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        all.extend(x86::Ssse3::detect().map(|k| Self(Kind::Ssse3(k))));
        #[cfg(target_arch = "aarch64")]
        all.extend(neon::Neon::detect().map(|k| Self(Kind::Neon(k))));
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        all.push(Self(Kind::Simd128(wasm::Simd128)));
        all
    }

    /// A short name: `scalar`, `ssse3`, `neon` or `simd128`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self.0 {
            Kind::Scalar => "scalar",
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Kind::Ssse3(_) => "ssse3",
            #[cfg(target_arch = "aarch64")]
            Kind::Neon(_) => "neon",
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Kind::Simd128(_) => "simd128",
        }
    }
}

/// Runs `$body` as a closure (`return` and `?` leave it, not the function around it), with
/// `$kernel` the [`Kernel`](simd::Kernel) of `$decoder`: compiled for the CPU feature of each, so
/// that what `$body` calls and the compiler inlines (a generic function marked
/// `#[inline(always)]`) keeps the kernel's loops free of calls.
macro_rules! with_kernel {
    ($decoder:expr, |$kernel:ident| $body:expr) => {
        match $decoder.0 {
            $crate::adjacency::simd::Kind::Scalar => {
                $crate::adjacency::simd::Scalar.enter(|$kernel| $body)
            }
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            $crate::adjacency::simd::Kind::Ssse3(kernel) => kernel.enter(|$kernel| $body),
            #[cfg(target_arch = "aarch64")]
            $crate::adjacency::simd::Kind::Neon(kernel) => kernel.enter(|$kernel| $body),
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            $crate::adjacency::simd::Kind::Simd128(kernel) => kernel.enter(|$kernel| $body),
        }
    };
}
pub(super) use with_kernel;

/// What a decoder does with one list or one line. Every kernel returns what [`Scalar`]
/// returns, for any bytes, and leaves the same values in the part of `out` that it says it
/// wrote.
pub(super) trait Kernel: Copy {
    /// The first `k` neighbours of a record; see [`svb::decode`].
    fn record(
        self,
        bytes: &[u8],
        v: u32,
        total: usize,
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt>;

    /// Words `from..k` of a record; see [`svb::resume`].
    fn resume(
        self,
        bytes: &[u8],
        total: usize,
        from: (usize, u32),
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt>;

    /// Short lists, up to the first long one; see [`short::read`]. It may write past the
    /// entries that it says it read, but never past `out`.
    fn shorts(
        self,
        codes: &[u8],
        v: u32,
        data: &[u8],
        base: u64,
        out: &mut [u32],
        ends: &mut [u64],
    ) -> Read;

    /// The short list of `v` alone, as [`shorts`](Self::shorts) reads it: whether it strictly
    /// increases.
    fn short(self, code: u8, v: u32, data: &[u8], out: &mut [u32]) -> bool;

    /// The lists before node `i` of a line; see [`short::before`].
    fn before(self, codes: &[u8; LINE], i: usize) -> Before;
}

/// The plain kernel, which runs everywhere.
#[derive(Clone, Copy, Debug)]
pub(super) struct Scalar;

impl Scalar {
    #[inline(always)]
    pub(super) fn enter<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}

impl Kernel for Scalar {
    #[inline(always)]
    fn record(
        self,
        bytes: &[u8],
        v: u32,
        total: usize,
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt> {
        svb::decode(bytes, v, total, k, out)
    }

    #[inline(always)]
    fn resume(
        self,
        bytes: &[u8],
        total: usize,
        (from, prev): (usize, u32),
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt> {
        svb::resume(bytes, total, from, prev, k, out)
    }

    #[inline(always)]
    fn shorts(
        self,
        codes: &[u8],
        v: u32,
        data: &[u8],
        base: u64,
        out: &mut [u32],
        ends: &mut [u64],
    ) -> Read {
        short::read(codes, v, data, base, out, ends)
    }

    #[inline(always)]
    fn short(self, code: u8, v: u32, data: &[u8], out: &mut [u32]) -> bool {
        short::read(&[code], v, data, 0, out, &mut [0]).rises
    }

    #[inline(always)]
    fn before(self, codes: &[u8; LINE], i: usize) -> Before {
        short::before(codes, i)
    }
}

/// The kernel of an instruction set: what is left over goes through the scalar code.
impl<L: Lanes> Kernel for L {
    #[inline(always)]
    fn record(
        self,
        bytes: &[u8],
        v: u32,
        total: usize,
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt> {
        // SAFETY: a value of `L` exists only where its CPU feature is available.
        unsafe { decode_with::<L>(bytes, v, total, k, out) }
    }

    #[inline(always)]
    fn resume(
        self,
        bytes: &[u8],
        total: usize,
        from: (usize, u32),
        k: usize,
        out: &mut [u32],
    ) -> Result<usize, Corrupt> {
        // SAFETY: a value of `L` exists only where its CPU feature is available.
        unsafe { resume_with::<L>(bytes, total, from, k, out) }
    }

    #[inline(always)]
    fn shorts(
        self,
        codes: &[u8],
        v: u32,
        data: &[u8],
        base: u64,
        out: &mut [u32],
        ends: &mut [u64],
    ) -> Read {
        // SAFETY: a value of `L` exists only where its CPU feature is available.
        unsafe { shorts_with::<L>(codes, v, data, base, out, ends) }
    }

    #[inline(always)]
    fn short(self, code: u8, v: u32, data: &[u8], out: &mut [u32]) -> bool {
        // SAFETY: a value of `L` exists only where its CPU feature is available.
        unsafe { short_with::<L>(code, v, data, out) }
    }

    #[inline(always)]
    fn before(self, codes: &[u8; LINE], i: usize) -> Before {
        // SAFETY: a value of `L` exists only where its CPU feature is available.
        unsafe { L::before(codes, i) }
    }
}

/// The primitives of one instruction set. A value of the type exists only where its CPU
/// feature is available. Every method may only be called there; that is each method's safety
/// condition, besides the bounds stated on `load` and `store`.
trait Lanes: Copy {
    /// Four 32-bit lanes.
    type V: Copy;
    /// `x` in every lane.
    unsafe fn splat(x: u32) -> Self::V;
    /// The 16 bytes at `bytes[at..at + 16]`, which must be inside `bytes`.
    unsafe fn load(bytes: &[u8], at: usize) -> Self::V;
    /// Shuffle, add one to each word, prefix sum, add the running value `prev`; returns
    /// the four values and the last one in every lane.
    unsafe fn group(data: Self::V, mask: &[u8; 16], prev: Self::V) -> (Self::V, Self::V);
    /// Writes the four lanes to `out[at..at + 4]`, which must be inside `out`.
    unsafe fn store(out: &mut [u32], at: usize, x: Self::V);
    /// Lane 0.
    unsafe fn first(x: Self::V) -> u32;
    /// The first four entries of a short list stored in `data`, whose node is in each lane of
    /// `node`: each plus 2^31, so that a comparison of signed integers orders them.
    unsafe fn entries(data: Self::V, width: &Width, node: Self::V) -> Self::V;
    /// `wrong`, and the bits of `lanes` where an entry of `x` is not above the one before it: in
    /// lane 0 that is the last one of `before`.
    unsafe fn falls(wrong: Self::V, before: Self::V, x: Self::V, lanes: &[u8; 16]) -> Self::V;
    /// Each lane plus 2^31.
    unsafe fn flip(x: Self::V) -> Self::V;
    /// Each lane plus 1.
    unsafe fn next(x: Self::V) -> Self::V;
    /// Whether every bit is 0.
    unsafe fn is_zero(x: Self::V) -> bool;
    /// As [`short::before`], for an instruction set that adds up bytes at once.
    #[inline(always)]
    unsafe fn before(codes: &[u8; LINE], i: usize) -> Before {
        short::before(codes, i)
    }
}

/// As [`svb::decode`], with the groups of four through `L`.
///
/// # Safety
///
/// `L`'s CPU feature is available.
#[inline(always)]
unsafe fn decode_with<L: Lanes>(
    bytes: &[u8],
    v: u32,
    total: usize,
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    let (control, base) = svb::prologue(bytes, v, total, k)?;
    // SAFETY: `L`'s feature is available (caller).
    unsafe { groups_from::<L>(bytes, control, (0, base), k, out) }
}

/// As [`svb::resume`], with the groups of four through `L`.
///
/// # Safety
///
/// `L`'s CPU feature is available.
#[inline(always)]
unsafe fn resume_with<L: Lanes>(
    bytes: &[u8],
    total: usize,
    (from, prev): (usize, u32),
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    assert!(
        from.is_multiple_of(4) && 4 <= from && from < k && k <= total,
        "words {from}..{k} of {total}"
    );
    let at = svb::data_start(bytes, total, from)?;
    // SAFETY: `L`'s feature is available (caller).
    unsafe { groups_from::<L>(bytes, at, (from, prev), k, out) }
}

/// Words `from..k` of a record, `from` a multiple of four below `k`, into
/// `out[..k - from]`: the data of word `from` starts at byte `at`, after the running
/// value `acc`. Returns the byte just past the last word read.
///
/// # Safety
///
/// `L`'s CPU feature is available.
#[inline(always)]
unsafe fn groups_from<L: Lanes>(
    bytes: &[u8],
    mut at: usize,
    (from, acc): (usize, u32),
    k: usize,
    out: &mut [u32],
) -> Result<usize, Corrupt> {
    // The bounds every load and store below relies on, checked here rather than trusted
    // from the callers.
    let want = k - from;
    assert!(
        want <= out.len(),
        "output of {} words for {want}",
        out.len()
    );
    assert!(at <= bytes.len(), "data at {at} of {} bytes", bytes.len());
    let groups = simd_groups(want, out.len());
    let first = from / 4;
    let mut g = 0;
    // SAFETY: `L`'s feature is available (caller).
    let mut prev = unsafe { L::splat(acc) };
    while g < groups && bytes.len() - at >= 16 {
        let c = bytes[first + g];
        // SAFETY: feature (caller); `at + 16 <= bytes.len()` (loop condition, and `at`
        // never passes `bytes.len()`: asserted at first, then grown by at most the 16
        // bytes that the condition saw).
        let data = unsafe { L::load(bytes, at) };
        // SAFETY: feature (caller).
        let (x, last) = unsafe { L::group(data, &SHUFFLE[usize::from(c)], prev) };
        // SAFETY: feature (caller); `4 * g + 4 <= 4 * groups <= out.len()`: `simd_groups`
        // returns `⌈want/4⌉` only if `out` has that many groups, else `⌊want/4⌋`, and
        // `4 * ⌊want/4⌋ <= want <= out.len()` (asserted above).
        unsafe { L::store(out, 4 * g, x) };
        prev = last;
        at += usize::from(svb::GROUP_LEN[usize::from(c)]);
        g += 1;
    }
    // SAFETY: feature (caller).
    let acc = unsafe { L::first(prev) };
    if 4 * g >= want {
        // The loop wrote every word; the last group may have had unused fields, which
        // its length counted. Count the used ones only (meaningful when `k == total`).
        let c = bytes[first + g - 1];
        let used = want - 4 * (g - 1);
        let mask = u8::try_from((1u32 << (2 * used)) - 1).unwrap_or(u8::MAX);
        Ok(at - usize::from(svb::GROUP_LEN[usize::from(c)])
            + usize::from(svb::GROUP_LEN[usize::from(c & mask)])
            - (4 - used))
    } else {
        svb::tail(bytes, (from + 4 * g, from), at, acc, k, out)
    }
}

/// Bytes that a read of short lists may take past them.
const AHEAD: usize = 16;
/// Entries that it may write past them: a group is four, and an empty list writes one.
const PAST: usize = 4;

/// As [`short::read`], a group of four entries at a time.
///
/// # Safety
///
/// `L`'s CPU feature is available.
#[inline(always)]
unsafe fn shorts_with<L: Lanes>(
    codes: &[u8],
    v: u32,
    data: &[u8],
    base: u64,
    out: &mut [u32],
    ends: &mut [u64],
) -> Read {
    // Every load and store below is inside when all these lists end `AHEAD` bytes and `PAST`
    // entries before the ends of `data` and `out`: the first test takes each list at its
    // longest, the second at its length.
    let ends_within =
        |bytes: usize, entries: usize| bytes + AHEAD <= data.len() && entries + PAST <= out.len();
    if !ends_within(codes.len() * SHORT_BYTES, codes.len() * SHORT) {
        let short = codes.iter().take_while(|&&c| c < PAST_SHORT);
        let (bytes, entries) = short.fold((0, 0), |(bytes, entries), &c| {
            let d = short::entries(c);
            (bytes + d * short::width(c), entries + d)
        });
        if !ends_within(bytes, entries) {
            return short::read(codes, v, data, base, out, ends);
        }
    }
    let (mut at, mut e, mut lists) = (0, 0, 0);
    // SAFETY: `L`'s feature is available (caller).
    let mut node = unsafe { L::splat(v) };
    // SAFETY: feature (caller).
    let mut wrong = unsafe { L::splat(0) };
    for (end, &code) in ends.iter_mut().zip(codes) {
        if code >= PAST_SHORT {
            break;
        }
        // SAFETY: feature (caller); `at` and `e` are the sums of the bytes and of the entries of
        // the lists before this one, so it ends `AHEAD` and `PAST` before the ends (above).
        wrong = unsafe { list_with::<L>(code, node, (data, at), (out, e), wrong) };
        at += short::entries(code) * short::width(code);
        e += short::entries(code);
        *end = base + widen(e);
        lists += 1;
        // SAFETY: feature (caller).
        node = unsafe { L::next(node) };
    }
    Read {
        lists,
        entries: e,
        bytes: at,
        // SAFETY: feature (caller).
        rises: unsafe { L::is_zero(wrong) },
    }
}

/// As [`shorts_with`], for one short list: whether it strictly increases.
///
/// # Safety
///
/// `L`'s CPU feature is available.
#[inline(always)]
unsafe fn short_with<L: Lanes>(code: u8, v: u32, data: &[u8], out: &mut [u32]) -> bool {
    if code >= PAST_SHORT || SHORT_BYTES + AHEAD > data.len() || SHORT + PAST > out.len() {
        return short::read(&[code], v, data, 0, out, &mut [0]).rises;
    }
    // SAFETY: `L`'s feature is available (caller).
    let node = unsafe { L::splat(v) };
    // SAFETY: feature (caller).
    let right = unsafe { L::splat(0) };
    // SAFETY: feature (caller); the longest list ends `AHEAD` and `PAST` before the ends (above).
    let wrong = unsafe { list_with::<L>(code, node, (data, 0), (out, 0), right) };
    // SAFETY: feature (caller).
    unsafe { L::is_zero(wrong) }
}

/// Reads the short list of `node`, which is in each lane: its bytes are at `data.1`, its entries go
/// to `out.1`. Returns `wrong`, with the lanes where it does not rise.
///
/// # Safety
///
/// `L`'s CPU feature is available, `code` is below [`PAST_SHORT`], and the list ends at least
/// [`AHEAD`] bytes before the end of `data.0` and [`PAST`] entries before the end of `out.0`.
#[inline(always)]
unsafe fn list_with<L: Lanes>(
    code: u8,
    node: L::V,
    (data, at): (&[u8], usize),
    (out, e): (&mut [u32], usize),
    mut wrong: L::V,
) -> L::V {
    let (d, width) = (short::entries(code), short::width(code));
    // Reads the entries from `j` on, `above` them the lanes that rise from the one before.
    let mut group = |j: usize, before: L::V, above: &[u8; 16]| {
        // SAFETY: feature (caller); `j` is 0 or below `d`, so the load ends at most `AHEAD` bytes
        // past this list (caller).
        let stored = unsafe { L::load(data, at + j * width) };
        // SAFETY: feature (caller).
        let x = unsafe { L::entries(stored, &WIDTHS[width - 1], node) };
        // SAFETY: feature (caller).
        wrong = unsafe { L::falls(wrong, before, x, above) };
        // SAFETY: feature (caller).
        let read = unsafe { L::flip(x) };
        // SAFETY: feature (caller); as the load: at most `PAST` entries past this list.
        unsafe { L::store(out, e + j, read) };
        x
    };
    // An empty list too: to test its degree first would cost more.
    let mut last = group(0, node, &ABOVE_FIRST[d]);
    let mut j = 4;
    while j < d {
        last = group(j, last, &ABOVE[d - j]);
        j += 4;
    }
    wrong
}

/// What reads four entries of one width.
#[repr(C, align(64))]
struct Width {
    /// Entry `i` to the low bytes of lane `i`, the others 0.
    shuffle: [u8; 16],
    /// `2^(8w − 1)`, the sign of an entry of `w` bytes, in each lane.
    sign: [u8; 16],
    /// 2^31 less that, in each lane: an entry xor its sign, less its sign, is the difference
    /// it stands for.
    bias: [u8; 16],
}

static WIDTHS: [Width; 4] = {
    let mut t = [const {
        Width {
            shuffle: [0x80; 16],
            sign: [0; 16],
            bias: [0; 16],
        }
    }; 4];
    let mut w = 0;
    while w < 4 {
        let sign = 1_u32 << (8 * w + 7);
        (t[w].sign, t[w].bias) = (lanes(sign), lanes((1 << 31) - sign));
        let mut at = 0;
        while at < 4 * (w + 1) {
            // Byte `at` of the stored entries is byte `at mod (w + 1)` of its entry.
            #[expect(clippy::cast_possible_truncation, reason = "below 16")]
            {
                t[w].shuffle[at / (w + 1) * 4 + at % (w + 1)] = at as u8;
            }
            at += 1;
        }
        w += 1;
    }
    t
};

/// `x` in every lane.
const fn lanes(x: u32) -> [u8; 16] {
    let x = x.to_le_bytes();
    let mut out = [0; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = x[i % 4];
        i += 1;
    }
    out
}

/// The lanes of a group that must be above the lane before, with `d` entries of the list from
/// the group on: the first `d`...
static ABOVE: [[u8; 16]; 16] = used_lanes(0);
/// ...and in the first group not lane 0, which has nothing before it.
static ABOVE_FIRST: [[u8; 16]; 16] = used_lanes(1);

/// Lanes `from` to `d` of four, for `d` from 0 to 15.
const fn used_lanes(from: usize) -> [[u8; 16]; 16] {
    let mut t = [[0; 16]; 16];
    let mut d = 0;
    while d < 16 {
        let mut byte = 4 * from;
        while byte < 16 && byte < 4 * d {
            t[d][byte] = 0xff;
            byte += 1;
        }
        d += 1;
    }
    t
}

/// The shuffle that spreads the data bytes of one control byte over four 32-bit lanes;
/// 0x80 marks a zero byte (`pshufb`, `tbl` and `swizzle` all give 0 for it).
static SHUFFLE: [[u8; 16]; 256] = {
    let mut t = [[0x80u8; 16]; 256];
    let mut c = 0;
    while c < 256 {
        let mut src = 0u8;
        let mut lane = 0;
        while lane < 4 {
            let len = ((c >> (2 * lane)) & 3) + 1;
            let mut b = 0;
            while b < len {
                t[c][lane * 4 + b] = src;
                src += 1;
                b += 1;
            }
            lane += 1;
        }
        c += 1;
    }
    t
};

/// Groups of four the SIMD loop may write: all of the first `k` words, and the last
/// partial group too when `out` has room for it.
#[inline]
fn simd_groups(k: usize, out_len: usize) -> usize {
    if out_len >= k.div_ceil(4) * 4 {
        k.div_ceil(4)
    } else {
        k / 4
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod x86 {
    #[cfg(target_arch = "x86")]
    use core::arch::x86::{
        __m128i, _mm_add_epi8, _mm_add_epi16, _mm_add_epi32, _mm_alignr_epi8, _mm_and_si128,
        _mm_andnot_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8, _mm_cmpgt_epi32, _mm_cvtsi128_si32,
        _mm_loadu_si128, _mm_madd_epi16, _mm_maddubs_epi16, _mm_movemask_epi8, _mm_or_si128,
        _mm_sad_epu8, _mm_set1_epi8, _mm_set1_epi16, _mm_set1_epi32, _mm_setzero_si128,
        _mm_shuffle_epi8, _mm_shuffle_epi32, _mm_slli_si128, _mm_storeu_si128, _mm_sub_epi8,
        _mm_xor_si128,
    };
    #[cfg(target_arch = "x86_64")]
    use core::arch::x86_64::{
        __m128i, _mm_add_epi8, _mm_add_epi16, _mm_add_epi32, _mm_alignr_epi8, _mm_and_si128,
        _mm_andnot_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8, _mm_cmpgt_epi32, _mm_cvtsi128_si32,
        _mm_loadu_si128, _mm_madd_epi16, _mm_maddubs_epi16, _mm_movemask_epi8, _mm_or_si128,
        _mm_sad_epu8, _mm_set1_epi8, _mm_set1_epi16, _mm_set1_epi32, _mm_setzero_si128,
        _mm_shuffle_epi8, _mm_shuffle_epi32, _mm_slli_si128, _mm_storeu_si128, _mm_sub_epi8,
        _mm_xor_si128,
    };

    use super::{Before, LINE, Lanes, Width};

    /// The bytes to keep of the node bytes of a line, for the lists before node `i`: from
    /// `LINE - i` on.
    static UNTIL: [u8; 2 * LINE] = {
        let mut t = [0; 2 * LINE];
        let mut i = 0;
        while i < LINE {
            t[i] = 0xff;
            i += 1;
        }
        t
    };

    /// SSSE3 was detected: only [`detect`](Self::detect) makes a value.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(in crate::adjacency) struct Ssse3(());

    impl Ssse3 {
        pub(super) fn detect() -> Option<Self> {
            std::arch::is_x86_feature_detected!("ssse3").then_some(Self(()))
        }

        /// Runs `f` compiled for SSSE3, with what the compiler inlines into it.
        #[inline]
        pub(in crate::adjacency) fn enter<R>(self, f: impl FnOnce(Self) -> R) -> R {
            #[target_feature(enable = "ssse3")]
            fn call<R>(kernel: Ssse3, f: impl FnOnce(Ssse3) -> R) -> R {
                f(kernel)
            }
            // SAFETY: a value of `Self` exists only where SSSE3 was detected.
            unsafe { call(self, f) }
        }
    }

    /// These 16 bytes.
    #[target_feature(enable = "ssse3")]
    #[inline]
    fn row(bytes: &[u8; 16]) -> __m128i {
        // SAFETY: the array has the 16 bytes read.
        unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) }
    }

    impl Lanes for Ssse3 {
        type V = __m128i;

        #[target_feature(enable = "ssse3")]
        #[inline]
        #[expect(clippy::cast_possible_wrap, reason = "the bits are what matters")]
        unsafe fn splat(x: u32) -> __m128i {
            _mm_set1_epi32(x as i32)
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn load(bytes: &[u8], at: usize) -> __m128i {
            // SAFETY: `bytes[at..at + 16]` is inside `bytes` (the method's contract).
            unsafe { _mm_loadu_si128(bytes.as_ptr().wrapping_add(at).cast()) }
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn group(data: __m128i, mask: &[u8; 16], prev: __m128i) -> (__m128i, __m128i) {
            let x = _mm_add_epi32(_mm_shuffle_epi8(data, row(mask)), _mm_set1_epi32(1));
            let x = _mm_add_epi32(x, _mm_slli_si128::<4>(x));
            let x = _mm_add_epi32(x, _mm_slli_si128::<8>(x));
            let x = _mm_add_epi32(x, prev);
            (x, _mm_shuffle_epi32::<0xff>(x))
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn store(out: &mut [u32], at: usize, x: __m128i) {
            // SAFETY: `out[at..at + 4]` is inside `out` (the method's contract).
            unsafe { _mm_storeu_si128(out.as_mut_ptr().wrapping_add(at).cast(), x) }
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        #[expect(clippy::cast_sign_loss, reason = "the bits are what matters")]
        unsafe fn first(x: __m128i) -> u32 {
            _mm_cvtsi128_si32(x) as u32
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn entries(data: __m128i, width: &Width, node: __m128i) -> __m128i {
            let x = _mm_shuffle_epi8(data, row(&width.shuffle));
            _mm_add_epi32(
                _mm_xor_si128(x, row(&width.sign)),
                _mm_add_epi32(row(&width.bias), node),
            )
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn falls(wrong: __m128i, before: __m128i, x: __m128i, lanes: &[u8; 16]) -> __m128i {
            let above = _mm_cmpgt_epi32(x, _mm_alignr_epi8::<12>(x, before));
            _mm_or_si128(wrong, _mm_andnot_si128(above, row(lanes)))
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn flip(x: __m128i) -> __m128i {
            _mm_xor_si128(x, _mm_set1_epi32(i32::MIN))
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn next(x: __m128i) -> __m128i {
            _mm_add_epi32(x, _mm_set1_epi32(1))
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn is_zero(x: __m128i) -> bool {
            _mm_movemask_epi8(_mm_cmpeq_epi8(x, _mm_setzero_si128())) == 0xffff
        }

        #[target_feature(enable = "ssse3")]
        #[inline]
        unsafe fn before(codes: &[u8; LINE], i: usize) -> Before {
            let zero = _mm_setzero_si128();
            let codes = codes.as_chunks::<16>().0;
            let keep = UNTIL[LINE - i..].as_chunks::<16>().0;
            let rows = [0, 1, 2].map(|r| _mm_and_si128(row(&codes[r]), row(&keep[r])));
            let (mut entries, mut more, mut all) = (zero, zero, zero);
            for x in rows {
                // Four times the entries of each short list, of which three rows come to 180 in
                // a byte, and that again for each byte of its width after the first.
                let four = _mm_and_si128(x, _mm_set1_epi8(4 * 15));
                let after = _mm_and_si128(x, _mm_set1_epi8(3));
                entries = _mm_add_epi8(entries, four);
                more = _mm_add_epi16(more, _mm_maddubs_epi16(four, after));
                all = _mm_or_si128(all, x);
            }
            // The two sums of eight bytes that `_mm_sad_epu8` gives, added up.
            let halves = |x| _mm_add_epi32(x, _mm_shuffle_epi32::<0b01_00_11_10>(x));
            let more = halves(_mm_madd_epi16(more, _mm_set1_epi16(1)));
            let more = _mm_add_epi32(more, _mm_shuffle_epi32::<0b10_11_00_01>(more));
            let mut longs = zero;
            // Most lines have no long list, and a reader asks for that first.
            if _mm_movemask_epi8(all) != 0 {
                for x in rows {
                    // A long list alone has the sign bit: less 255 is one more.
                    longs = _mm_sub_epi8(longs, _mm_cmpgt_epi8(zero, x));
                }
                longs = halves(_mm_sad_epu8(longs, zero));
            }
            let entries = halves(_mm_sad_epu8(entries, zero));
            #[expect(clippy::cast_sign_loss, reason = "sums below 2^16")]
            let [entries, more, longs] =
                [entries, more, longs].map(|x| _mm_cvtsi128_si32(x) as u32);
            Before {
                entries: entries / 4,
                bytes: (entries + more) / 4,
                longs,
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use core::arch::aarch64::{
        uint32x4_t, vaddq_u32, vbicq_u32, vcgtq_s32, vdupq_laneq_u32, vdupq_n_u32, veorq_u32,
        vextq_u32, vgetq_lane_u32, vld1q_u8, vmaxvq_u32, vorrq_u32, vqtbl1q_u8,
        vreinterpretq_s32_u32, vreinterpretq_u8_u32, vreinterpretq_u32_u8, vst1q_u32,
    };

    use super::{Lanes, Width};

    /// NEON was detected: only [`detect`](Self::detect) makes a value.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(in crate::adjacency) struct Neon(());

    impl Neon {
        pub(super) fn detect() -> Option<Self> {
            std::arch::is_aarch64_feature_detected!("neon").then_some(Self(()))
        }

        /// Runs `f` compiled for NEON, with what the compiler inlines into it.
        #[inline]
        pub(in crate::adjacency) fn enter<R>(self, f: impl FnOnce(Self) -> R) -> R {
            #[target_feature(enable = "neon")]
            fn call<R>(kernel: Neon, f: impl FnOnce(Neon) -> R) -> R {
                f(kernel)
            }
            // SAFETY: a value of `Self` exists only where NEON was detected.
            unsafe { call(self, f) }
        }
    }

    /// These 16 bytes.
    #[target_feature(enable = "neon")]
    #[inline]
    fn row(bytes: &[u8; 16]) -> uint32x4_t {
        // SAFETY: the array has the 16 bytes read.
        vreinterpretq_u32_u8(unsafe { vld1q_u8(bytes.as_ptr()) })
    }

    /// Byte `i` of the result is byte `by[i]` of `data`, or 0 where `by[i]` is 0x80.
    #[target_feature(enable = "neon")]
    #[inline]
    fn shuffle(data: uint32x4_t, by: &[u8; 16]) -> uint32x4_t {
        let by = vreinterpretq_u8_u32(row(by));
        vreinterpretq_u32_u8(vqtbl1q_u8(vreinterpretq_u8_u32(data), by))
    }

    impl Lanes for Neon {
        type V = uint32x4_t;

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn splat(x: u32) -> uint32x4_t {
            vdupq_n_u32(x)
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn load(bytes: &[u8], at: usize) -> uint32x4_t {
            // SAFETY: `bytes[at..at + 16]` is inside `bytes` (the method's contract).
            vreinterpretq_u32_u8(unsafe { vld1q_u8(bytes.as_ptr().wrapping_add(at)) })
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn group(
            data: uint32x4_t,
            mask: &[u8; 16],
            prev: uint32x4_t,
        ) -> (uint32x4_t, uint32x4_t) {
            let zero = vdupq_n_u32(0);
            let x = vaddq_u32(shuffle(data, mask), vdupq_n_u32(1));
            let x = vaddq_u32(x, vextq_u32::<3>(zero, x));
            let x = vaddq_u32(x, vextq_u32::<2>(zero, x));
            let x = vaddq_u32(x, prev);
            (x, vdupq_laneq_u32::<3>(x))
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn store(out: &mut [u32], at: usize, x: uint32x4_t) {
            // SAFETY: `out[at..at + 4]` is inside `out` (the method's contract).
            unsafe { vst1q_u32(out.as_mut_ptr().wrapping_add(at), x) }
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn first(x: uint32x4_t) -> u32 {
            vgetq_lane_u32::<0>(x)
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn entries(data: uint32x4_t, width: &Width, node: uint32x4_t) -> uint32x4_t {
            let x = veorq_u32(shuffle(data, &width.shuffle), row(&width.sign));
            vaddq_u32(x, vaddq_u32(row(&width.bias), node))
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn falls(
            wrong: uint32x4_t,
            before: uint32x4_t,
            x: uint32x4_t,
            lanes: &[u8; 16],
        ) -> uint32x4_t {
            let last = vreinterpretq_s32_u32(vextq_u32::<3>(before, x));
            let above = vcgtq_s32(vreinterpretq_s32_u32(x), last);
            vorrq_u32(wrong, vbicq_u32(row(lanes), above))
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn flip(x: uint32x4_t) -> uint32x4_t {
            veorq_u32(x, vdupq_n_u32(1 << 31))
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn next(x: uint32x4_t) -> uint32x4_t {
            vaddq_u32(x, vdupq_n_u32(1))
        }

        #[target_feature(enable = "neon")]
        #[inline]
        unsafe fn is_zero(x: uint32x4_t) -> bool {
            vmaxvq_u32(x) == 0
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        i8x16_swizzle, i32x4_add, i32x4_gt, i32x4_shuffle, u32x4_extract_lane, u32x4_splat, v128,
        v128_andnot, v128_any_true, v128_load, v128_or, v128_store, v128_xor,
    };

    use super::{Lanes, Width};

    /// `simd128`, enabled at compile time: its value intrinsics are safe functions.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(in crate::adjacency) struct Simd128;

    impl Simd128 {
        #[inline(always)]
        pub(in crate::adjacency) fn enter<R>(self, f: impl FnOnce(Self) -> R) -> R {
            f(self)
        }
    }

    /// These 16 bytes.
    #[inline]
    fn row(bytes: &[u8; 16]) -> v128 {
        // SAFETY: the array has the 16 bytes read; `v128_load` reads unaligned.
        unsafe { v128_load(bytes.as_ptr().cast()) }
    }

    impl Lanes for Simd128 {
        type V = v128;

        #[inline]
        unsafe fn splat(x: u32) -> v128 {
            u32x4_splat(x)
        }

        #[inline]
        unsafe fn load(bytes: &[u8], at: usize) -> v128 {
            // SAFETY: `bytes[at..at + 16]` is inside `bytes` (the method's contract);
            // `v128_load` reads unaligned.
            unsafe { v128_load(bytes.as_ptr().wrapping_add(at).cast()) }
        }

        #[inline]
        unsafe fn group(data: v128, mask: &[u8; 16], prev: v128) -> (v128, v128) {
            let zero = u32x4_splat(0);
            let x = i32x4_add(i8x16_swizzle(data, row(mask)), u32x4_splat(1));
            let x = i32x4_add(x, i32x4_shuffle::<0, 4, 5, 6>(zero, x));
            let x = i32x4_add(x, i32x4_shuffle::<0, 1, 4, 5>(zero, x));
            let x = i32x4_add(x, prev);
            (x, i32x4_shuffle::<3, 3, 3, 3>(x, x))
        }

        #[inline]
        unsafe fn store(out: &mut [u32], at: usize, x: v128) {
            // SAFETY: `out[at..at + 4]` is inside `out` (the method's contract).
            unsafe { v128_store(out.as_mut_ptr().wrapping_add(at).cast(), x) }
        }

        #[inline]
        unsafe fn first(x: v128) -> u32 {
            u32x4_extract_lane::<0>(x)
        }

        #[inline]
        unsafe fn entries(data: v128, width: &Width, node: v128) -> v128 {
            let x = v128_xor(i8x16_swizzle(data, row(&width.shuffle)), row(&width.sign));
            i32x4_add(x, i32x4_add(row(&width.bias), node))
        }

        #[inline]
        unsafe fn falls(wrong: v128, before: v128, x: v128, lanes: &[u8; 16]) -> v128 {
            let above = i32x4_gt(x, i32x4_shuffle::<3, 4, 5, 6>(before, x));
            v128_or(wrong, v128_andnot(row(lanes), above))
        }

        #[inline]
        unsafe fn flip(x: v128) -> v128 {
            v128_xor(x, u32x4_splat(1 << 31))
        }

        #[inline]
        unsafe fn next(x: v128) -> v128 {
            i32x4_add(x, u32x4_splat(1))
        }

        #[inline]
        unsafe fn is_zero(x: v128) -> bool {
            !v128_any_true(x)
        }
    }
}
