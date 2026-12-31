// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The parallel facade: chunk boundaries, results in input order, reservations given
//! back on every path, and the same results with and without threads.

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use std::num::NonZeroUsize;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

mod support;

use everygraph_core::par::*;
use everygraph_core::{
    Budget, InsufficientBudget, MAX_ALLOCATION_BYTES, Memory, MemoryError, SegColumns, SegVec,
    widen,
};
use support::Rng;

fn grain(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

/// The boundaries the module documents, computed the slow way.
fn expected_ranges(len: usize, grain: usize) -> Vec<Range<usize>> {
    (0..len)
        .step_by(grain)
        .map(|start| start..len.min(start.saturating_add(grain)))
        .collect()
}

/// Lengths and grains around every boundary case: empty input, grain larger than
/// the input, exact multiples, one element over, and the largest grain there is.
const CASES: &[(usize, usize)] = &[
    (0, 1),
    (0, 8),
    (1, 1),
    (1, 8),
    (8, 8),
    (9, 8),
    (64, 8),
    (65, 8),
    (1000, 1),
    (1000, 7),
    (1000, 999),
    (1000, 1000),
    (1000, 1001),
    (1000, usize::MAX),
];

/// Every chunking helper cuts `0..len` at the boundaries the module documents, for
/// every case of [`CASES`]: `map_ranges` returns the chunks in order, `for_each_range`
/// and `for_each_chunk_mut` visit each once.
#[test]
fn every_helper_cuts_at_the_documented_boundaries() {
    for &(len, g) in CASES {
        let expected = expected_ranges(len, g);
        assert_eq!(
            map_ranges(len, grain(g), |range| range),
            expected,
            "len {len}, grain {g}"
        );

        let seen = Mutex::new(Vec::new());
        for_each_range(len, grain(g), |range| seen.lock().unwrap().push(range));
        let mut seen = seen.into_inner().unwrap();
        seen.sort_unstable_by_key(|range| range.start);
        assert_eq!(seen, expected, "len {len}, grain {g}");

        let mut data = vec![0_usize; len];
        let calls = AtomicU64::new(0);
        for_each_chunk_mut(&mut data, grain(g), |start, chunk| {
            calls.fetch_add(1, Ordering::Relaxed);
            assert!(chunk.len() <= g && !chunk.is_empty());
            for (i, slot) in chunk.iter_mut().enumerate() {
                *slot += start + i + 1;
            }
        });
        assert!(
            data.iter().enumerate().all(|(i, &x)| x == i + 1),
            "len {len}, grain {g}"
        );
        assert_eq!(calls.into_inner(), to_u64(expected.len()));
    }
}

/// Terms spread over forty orders of magnitude, so that their sum depends on how the
/// additions are grouped. Only exactly rounded operations are used to build them:
/// `powi` has unspecified precision, and Miri perturbs it on purpose.
fn terms() -> Vec<f64> {
    const SCALES: [f64; 5] = [1e-20, 1e-10, 1.0, 1e10, 1e20];
    (1..=5000_u32)
        .zip(SCALES.iter().cycle())
        .map(|(i, scale)| {
            let sign = if i % 3 == 0 { -1.0 } else { 1.0 };
            sign * scale / f64::from(i)
        })
        .collect()
}

/// A reduction written the way kernels will write it: one partial per chunk, folded
/// in chunk order on the calling thread.
fn chunked_sum(values: &[f64], g: usize) -> f64 {
    map_ranges(values.len(), grain(g), |range| {
        values[range].iter().sum::<f64>()
    })
    .into_iter()
    .sum()
}

/// The same reduction with no facade at all.
fn reference_sum(values: &[f64], g: usize) -> f64 {
    values
        .chunks(g)
        .map(|chunk| chunk.iter().sum::<f64>())
        .sum()
}

#[test]
fn float_partials_come_back_in_chunk_order_bit_for_bit() {
    let values = terms();
    for g in [1, 3, 64, 1000, 5000, 9999] {
        let partials = map_ranges(values.len(), grain(g), |range| {
            values[range].iter().sum::<f64>().to_bits()
        });
        let expected: Vec<u64> = values
            .chunks(g)
            .map(|chunk| chunk.iter().sum::<f64>().to_bits())
            .collect();
        assert_eq!(partials, expected, "grain {g}");
        assert_eq!(
            chunked_sum(&values, g).to_bits(),
            reference_sum(&values, g).to_bits(),
            "grain {g}"
        );
    }
}

/// Why the boundaries must not move with the thread count: the same numbers grouped
/// differently give a different sum. `1e16 + 1.0` rounds back to `1e16`, so adding
/// the ones one at a time loses them all, while adding them in pairs does not.
#[test]
fn grouping_changes_a_float_sum() {
    let values = [1e16, 1.0, 1.0, 1.0, 1.0];
    assert_eq!(chunked_sum(&values, 5).to_bits(), 1e16_f64.to_bits());
    assert_eq!(
        chunked_sum(&values, 2).to_bits(),
        (1e16_f64 + 4.0).to_bits()
    );
}

/// The pool `with_threads` installs is the one the facade's functions run on.
#[test]
fn with_threads_runs_the_facade_on_a_pool_of_that_size() {
    let values = terms();
    let expected = reference_sum(&values, 64).to_bits();
    for threads in [1, 3, 8] {
        let (sum, seen) = with_threads(grain(threads), || {
            let workers = Mutex::new(std::collections::BTreeSet::new());
            for_each_range(1 << 12, grain(1), |_| {
                workers.lock().unwrap().insert(rayon_index().unwrap_or(0));
            });
            (
                chunked_sum(&values, 64).to_bits(),
                workers.into_inner().unwrap(),
            )
        })
        .unwrap();
        assert_eq!(sum, expected, "threads {threads}");
        if cfg!(feature = "parallel") {
            assert!(seen.len() <= threads && seen.iter().all(|&w| w < threads));
        }
    }
}

/// [`sum_over_threads`] runs its function once on each thread of the call's pool, or once
/// without threads, and gives `None` when any thread does.
#[test]
fn a_sum_over_threads_counts_each_thread_of_the_pool_once() {
    for threads in [1, 2, 5] {
        let (sum, none) = with_threads(grain(threads), || {
            let sum = sum_over_threads(|| Some(to_u64(rayon_index().map_or(1, |i| 1 << i))));
            let none = sum_over_threads(|| rayon_index().filter(|&i| i > 0).map(to_u64));
            (sum, none)
        })
        .unwrap();
        let expected = if cfg!(feature = "parallel") {
            (1 << threads) - 1
        } else {
            1
        };
        assert_eq!(sum, Some(expected), "threads {threads}");
        assert_eq!(none, None, "threads {threads}");
    }
}

/// A call inside another on as many threads runs on the pool of that one: the parts of a
/// build, each with its threads, start none of their own. On fewer or more it has a pool
/// that has as many.
#[cfg(feature = "parallel")]
#[test]
fn a_call_on_the_threads_of_its_caller_runs_on_them() {
    thread_local! {
        static OF_CALLER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    for (outer, inner) in [(1, 1), (3, 3), (3, 1), (1, 3)] {
        let ran = with_threads(grain(outer), || {
            rayon::broadcast(|_| OF_CALLER.set(true));
            with_threads(grain(inner), || rayon::broadcast(|_| OF_CALLER.get())).unwrap()
        });
        let on_callers = vec![outer == inner; inner];
        assert_eq!(ran.unwrap(), on_callers, "{inner} in {outer}");
    }
}

/// [`in_call`] runs on the pool of the call inside [`with_threads`], and outside any on
/// a pool of one thread, never on rayon's global pool of a thread per core. The threads
/// counted are those [`sum_over_threads`] reaches.
#[test]
fn in_call_runs_on_the_call_pool_or_on_one_thread() {
    let threads = || in_call(|| sum_over_threads(|| Some(1))).unwrap();
    assert_eq!(threads(), Some(1), "outside a call");
    for n in [2, 5] {
        let inside = with_threads(grain(n), threads).unwrap();
        let expected = if cfg!(feature = "parallel") { n } else { 1 };
        assert_eq!(inside, Some(to_u64(expected)), "in a call of {n} threads");
    }
}

/// A call that is asked to stop in its third chunk runs no other one, in every function
/// that takes chunks: the stop is seen before each, and the call then says so in place of
/// its value.
#[test]
fn a_call_asked_to_stop_runs_no_further_chunk() {
    type Pass = fn(&(dyn Fn() + Sync));
    const LEN: usize = 100;
    let passes: [(&str, Pass); 7] = [
        ("for_each_range", |f| for_each_range(LEN, grain(8), |_| f())),
        ("map_ranges", |f| {
            map_ranges(LEN, grain(8), |_| f());
        }),
        ("for_each_chunk_mut", |f| {
            for_each_chunk_mut(&mut [0; LEN], grain(8), |_, _| f());
        }),
        ("for_each_range_mut", |f| {
            let offsets: Vec<usize> = (0..=10).collect();
            for_each_range_mut(&mut [0; 10][..], &offsets, grain(1), |_, _| f());
        }),
        ("a segment's chunks", |f| {
            let mut v = SegVec::new(&Memory::unlimited(), "stopped");
            v.try_resize(LEN, 0_u32).unwrap();
            v.for_each_chunk_mut(grain(8), |_, _| f());
        }),
        ("scatter", |f| {
            let emit = |_: usize, sink: &mut Sink<'_, &mut [u32]>| {
                f();
                sink.push(0, 0);
                Ok::<(), MemoryError>(())
            };
            let out = [&mut [0_u32; 10][..]];
            scatter(&Memory::unlimited(), "stopped", 10, grain(1), emit, out).unwrap();
        }),
        ("advance", |f| {
            for _ in 0..10 {
                f();
                advance(3);
            }
        }),
    ];
    for (name, pass) in passes {
        let watch = Arc::new(Watch::default());
        let calls = AtomicU64::new(0);
        let third = || {
            if calls.fetch_add(1, Ordering::Relaxed) == 2 {
                watch.stop();
            }
        };
        let out = with_threads_until(grain(1), &watch, || pass(&third)).unwrap();
        assert_eq!(out, Err(Stopped), "{name}");
        assert_eq!(calls.into_inner(), 3, "{name}");
    }
}

/// On several threads each ends at its next chunk. A call that nobody stops gives its
/// value, one that was asked to stop in its last chunk does not, and a call that has no
/// watch, or another one, goes on.
#[test]
fn a_stop_reaches_the_threads_of_its_call_alone() {
    for threads in [1, 2, 8] {
        let watch = Arc::new(Watch::default());
        let all = || map_ranges(1000, grain(1), |r| r.start).len();
        assert_eq!(
            with_threads_until(grain(threads), &watch, all),
            Ok(Ok(1000)),
            "{threads}"
        );
        let out = with_threads_until(grain(threads), &watch, || {
            // Every thread meets the stop: none of the later passes runs.
            for_each_range(threads, grain(1), |_| watch.stop());
            all()
        });
        assert_eq!(out, Ok(Err(Stopped)), "{threads}");
        let last = with_threads_until(grain(threads), &watch, || 7);
        assert_eq!(last, Ok(Err(Stopped)), "{threads}: asked before it began");
        assert_eq!(with_threads(grain(threads), all), Ok(1000), "{threads}");
        let other = Arc::new(Watch::default());
        assert_eq!(
            with_threads_until(grain(threads), &other, all),
            Ok(Ok(1000)),
            "{threads}"
        );
        assert_eq!(all(), 1000, "the caller's thread keeps no watch");
    }
}

/// Work that is told of ends within 2^16 of a stop, whoever tells of it and in steps of
/// any size, and a watch asks for the stop itself at the entries it was given.
#[test]
fn told_work_ends_soon_after_a_stop() {
    let (one, look) = (grain(1), 1_u64 << 16);
    for step in [1, 1000, look + 1] {
        let (watch, done) = (Arc::new(Watch::default()), AtomicU64::new(0));
        let out = with_threads_until(one, &watch, || {
            loop {
                if done.fetch_add(step, Ordering::Relaxed) == 10 * step {
                    watch.stop();
                }
                worked(step);
            }
        });
        assert_eq!(out, Ok(Err::<(), _>(Stopped)));
        assert!(done.into_inner() <= 11 * step + look, "{step}");
    }

    let watch = Arc::new(Watch::default());
    let passed = AtomicU64::new(0);
    let out = with_threads_until(one, &watch, || {
        // As short as a loop can be that sees the stop.
        for i in watched(0..look) {
            assert_eq!(i, passed.fetch_add(1, Ordering::Relaxed));
            if i == 5 {
                watch.stop();
            }
        }
    });
    assert_eq!(out, Ok(Err(Stopped)));
    assert!(passed.into_inner() < look);

    let watch = Arc::new(Watch::until(25));
    let read = || (0..10).for_each(|_| advance(10));
    assert_eq!(with_threads_until(one, &watch, read), Ok(Err(Stopped)));
    assert_eq!(watch.read(), 30);
}

/// A panic of a watched call goes on to its caller with its own value.
#[test]
fn a_panic_of_a_watched_call_is_not_a_stop() {
    for threads in [1, 3] {
        let watch = Arc::new(Watch::default());
        let own = || with_threads_until(grain(threads), &watch, || -> () { panic!("its own") });
        let payload = std::panic::catch_unwind(AssertUnwindSafe(own)).unwrap_err();
        assert_eq!(payload.downcast_ref(), Some(&"its own"));
    }
}

/// What a call reads is counted in its watch from every thread, and a call without one
/// counts nowhere.
#[test]
fn a_watch_counts_what_its_call_read() {
    for threads in [1, 4] {
        let watch = Arc::new(Watch::default());
        let read = || for_each_range(100, grain(7), |r| advance(to_u64(r.len())));
        with_threads(grain(threads), read).unwrap();
        assert_eq!(watch.read(), 0);
        for passes in 1..3 {
            assert_eq!(with_threads_until(grain(threads), &watch, read), Ok(Ok(())));
            assert_eq!(watch.read(), 100 * passes);
        }
    }
}

/// The index of the current worker in the current pool, when there is one.
fn rayon_index() -> Option<usize> {
    #[cfg(feature = "parallel")]
    {
        rayon::current_thread_index()
    }
    #[cfg(not(feature = "parallel"))]
    {
        None
    }
}

#[cfg(feature = "parallel")]
#[test]
fn results_do_not_depend_on_the_thread_count() {
    let values = terms();
    let expected = reference_sum(&values, 64).to_bits();
    for threads in [1, 2, 3, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            assert_eq!(rayon::current_num_threads(), threads);
            assert_eq!(chunked_sum(&values, 64).to_bits(), expected);

            let mut doubled = values.clone();
            for_each_chunk_mut(&mut doubled, grain(64), |start, chunk| {
                for (i, value) in chunk.iter_mut().enumerate() {
                    *value = 2.0 * values[start + i];
                }
            });
            assert!(doubled.iter().zip(&values).all(|(d, v)| *d == 2.0 * v));
        });
    }
}

/// The levels of a split do not hold the locals of its tasks: a thread that waits for one half
/// of a split runs tasks of others on the same stack, and with some tens of KiB at each level
/// it would overflow. So the task that starts deepest in a split of 1,024 is less than the
/// locals of one task below the only task of a split of one. In a test build the compiler
/// inlines the tasks of `for_each_range` and `for_each_range_mut` alone; the other two forms
/// run theirs by the same function. Named `full_size`, which Miri skips: it gives a local
/// any address.
#[test]
fn the_locals_of_a_task_are_not_in_every_level_of_a_split_full_size() {
    const LOCALS: usize = 1 << 16;
    let deepest = AtomicUsize::new(usize::MAX);
    let task = || {
        let locals = std::hint::black_box([0_u8; LOCALS]);
        deepest.fetch_min((&raw const locals).addr(), Ordering::Relaxed);
    };
    let run = |form: usize, tasks: usize| {
        let mut data = vec![0_u8; tasks];
        let offsets: Vec<usize> = (0..=tasks).collect();
        match form {
            0 => for_each_range(tasks, grain(1), |_| task()),
            1 => drop(map_ranges(tasks, grain(1), |_| task())),
            2 => for_each_chunk_mut(&mut data, grain(1), |_, _| task()),
            _ => for_each_range_mut(&mut data[..], &offsets, grain(1), |_, _: &mut [u8]| task()),
        }
        deepest.swap(usize::MAX, Ordering::Relaxed)
    };
    with_threads(grain(1), || {
        for form in 0..4 {
            let (one, many) = (run(form, 1), run(form, 1 << 10));
            assert!(one - many < LOCALS, "form {form}: {} bytes", one - many);
        }
    })
    .unwrap();
}

/// Chunks are handed out one at a time: while one of two threads works on a long chunk,
/// the other runs every other chunk, wherever the long one is. In groups of chunks, those
/// behind the long one in its group would wait for it.
#[cfg(feature = "parallel")]
#[test]
fn no_chunk_waits_for_a_long_one() {
    const CHUNKS: usize = 64;
    let (done, more) = (Mutex::new(0), std::sync::Condvar::new());
    // The long chunk goes on until the others are done, or for ten seconds.
    let work = |chunk: usize, long: usize| {
        let mut done = done.lock().unwrap();
        if chunk != long {
            *done += 1;
            more.notify_one();
            return;
        }
        let most = std::time::Duration::from_secs(10);
        let (done, _) = more
            .wait_timeout_while(done, most, |done| *done < CHUNKS - 1)
            .unwrap();
        // Lets go of the lock before a failure, so that the message is this one.
        let ran = *done;
        drop(done);
        assert_eq!(ran, CHUNKS - 1, "chunks run beside chunk {long}");
    };
    let one = grain(1);
    let offsets: Vec<usize> = (0..=CHUNKS).collect();
    for long in [0, 1, CHUNKS / 2, CHUNKS - 1] {
        let hand_outs: [&(dyn Fn() + Sync); 4] = [
            &|| for_each_range(CHUNKS, one, |r| work(r.start, long)),
            &|| {
                map_ranges(CHUNKS, one, |r| work(r.start, long));
            },
            &|| for_each_chunk_mut(&mut [0_u8; CHUNKS], one, |at, _| work(at, long)),
            &|| {
                let data = &mut [0_u8; CHUNKS][..];
                for_each_range_mut(data, &offsets, one, |at, _| work(at, long));
            },
        ];
        for hand_out in hand_outs {
            *done.lock().unwrap() = 0;
            with_threads(grain(2), hand_out).unwrap();
        }
    }
}

fn to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap()
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap()
}

/// Random non-decreasing offsets within data of `len` rows, with empty ranges, a
/// first offset above zero and a last one below `len` among the cases.
fn random_offsets(rng: &mut Rng, len: usize) -> Vec<usize> {
    let begin = rng.below(len + 1);
    let end = begin + rng.below(len - begin + 1);
    let ranges = rng.below(24);
    let mut offsets: Vec<usize> = (0..ranges.saturating_sub(1))
        .map(|_| begin + rng.below(end - begin + 1))
        .collect();
    offsets.sort_unstable();
    if ranges > 0 {
        offsets.insert(0, begin);
        offsets.push(end);
    } else if rng.below(2) == 0 {
        offsets.push(begin);
    }
    offsets
}

/// What every ranged test does to a range: checks that it is the right part of the
/// data (rows start as their position), then writes something that depends on the
/// range's index and on the order inside it.
fn mark(offsets: &[usize], i: usize, range: &mut [u64]) {
    let start = offsets[i];
    assert_eq!(range.len(), offsets[i + 1] - start, "range {i}");
    assert!(range.iter().zip(start..).all(|(&x, p)| x == to_u64(p)));
    range.reverse();
    for x in range {
        *x += to_u64(i + 1) << 32;
    }
}

/// `mark` on the first column; the second, also positions, is reversed.
fn mark_pair(offsets: &[usize], i: usize, (a, b): (&mut [u64], &mut [u32])) {
    assert!(b.iter().zip(offsets[i]..).all(|(&x, p)| x == to_u32(p)));
    b.reverse();
    mark(offsets, i, a);
}

/// The result of `mark_pair` on every range, computed one range at a time.
fn marked(len: usize, offsets: &[usize]) -> (Vec<u64>, Vec<u32>) {
    let mut a: Vec<u64> = (0..to_u64(len)).collect();
    let mut b: Vec<u32> = (0..to_u32(len)).collect();
    for i in 0..offsets.len().saturating_sub(1) {
        let range = offsets[i]..offsets[i + 1];
        mark_pair(offsets, i, (&mut a[range.clone()], &mut b[range]));
    }
    (a, b)
}

/// Runs `mark` through the facade on one and two columns, flat and segmented,
/// checking that each range is handed out exactly once; returns the flat result.
fn ranged(len: usize, offsets: &[usize], g: usize, bits: &[u32]) -> (Vec<u64>, Vec<u32>) {
    let ranges = offsets.len().saturating_sub(1);
    let calls: Vec<AtomicU64> = (0..ranges).map(|_| AtomicU64::new(0)).collect();
    let call = |i: usize| calls[i].fetch_add(1, Ordering::Relaxed);
    let calls_were = |n| calls.iter().all(|c| c.swap(0, Ordering::Relaxed) == n);
    let once = || calls_were(1);
    let one = |i, a: &mut [u64]| {
        call(i);
        mark(offsets, i, a);
    };
    let two = |i, columns: (&mut [u64], &mut [u32])| {
        call(i);
        mark_pair(offsets, i, columns);
    };
    let positions: Vec<u64> = (0..to_u64(len)).collect();
    let mut a = positions.clone();
    for_each_range_mut(&mut a[..], offsets, grain(g), one);
    assert!(once());
    let mut pair = (positions.clone(), (0..to_u32(len)).collect::<Vec<_>>());
    for_each_range_mut((&mut pair.0[..], &mut pair.1[..]), offsets, grain(g), two);
    assert!(once() && pair.0 == a);
    // A range longer than a segment is refused before any call, data unchanged.
    let longest = offsets.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    let memory = Memory::unlimited();
    for &b in bits {
        let fits = longest <= 1 << b;
        let (expected, times) = if fits { (&a, 1) } else { (&positions, 0) };
        let check = |result: Result<(), MemoryError>| {
            assert_eq!(result.is_ok(), fits, "segments of 2^{b}");
            assert!(calls_were(times), "segments of 2^{b}");
        };
        let mut first = SegVec::<u64>::with_segment_bits(&memory, "ranges", b);
        first.try_extend_from_slice(&positions).unwrap();
        check(first.for_each_range_mut(offsets, grain(g), one));
        assert!(first.iter().eq(expected.iter()), "segments of 2^{b}");
        first.fill(0);
        first.for_each_chunk_mut(grain(1), |p, x| x[0] = to_u64(p));
        let mut second = SegVec::<u32>::with_segment_bits(&memory, "ranges", b);
        second
            .try_extend_from_slice(&(0..to_u32(len)).collect::<Vec<_>>())
            .unwrap();
        check((&mut first, &mut second).for_each_range_mut(offsets, grain(g), two));
        assert!(first.iter().eq(expected.iter()), "segments of 2^{b}");
        let second_expected: Vec<u32> = if fits {
            pair.1.clone()
        } else {
            (0..to_u32(len)).collect()
        };
        assert!(
            second.iter().eq(second_expected.iter()),
            "segments of 2^{b}"
        );
    }
    pair
}

const GRAINS: [usize; 6] = [1, 2, 3, 7, 64, usize::MAX];

#[test]
fn ranged_writes_hand_out_each_range_once_flat_and_segmented() {
    let mut rng = Rng::new(28);
    for case in 0..18 {
        let len = rng.below(48);
        let offsets = random_offsets(&mut rng, len);
        let g = GRAINS[case % GRAINS.len()];
        let result = ranged(len, &offsets, g, &[0, 2, 4, 27]);
        assert_eq!(result, marked(len, &offsets), "case {case}");
    }
    // Many short ranges in tasks of 64: the ranges are cut at the middle task, so the
    // cuts nest only as deep as the log of the tasks, and no thread's stack overflows.
    let ranges = support::sized(1 << 22, 1 << 8);
    let offsets: Vec<usize> = (0..=ranges).collect();
    let mut data = vec![0_u32; ranges];
    with_threads(grain(4), || {
        for_each_range_mut(&mut data[..], &offsets, grain(64), |i, r| r.fill(to_u32(i)));
    })
    .unwrap();
    assert!(data.iter().enumerate().all(|(i, &x)| x == to_u32(i)));
}

#[test]
fn ranged_writes_take_offsets_of_any_width() {
    let offsets = [1_usize, 1, 4, 9, 9];
    let expected = marked(10, &offsets).0;
    let narrow: Vec<u32> = offsets.iter().map(|&o| to_u32(o)).collect();
    let wide: Vec<u64> = offsets.iter().map(|&o| to_u64(o)).collect();
    let mut a: Vec<u64> = (0..10).collect();
    let mut b = a.clone();
    for_each_range_mut(&mut a[..], &narrow, grain(2), |i, r| mark(&offsets, i, r));
    for_each_range_mut(&mut b[..], &wide, grain(2), |i, r| mark(&offsets, i, r));
    assert_eq!((a, b), (expected.clone(), expected));
}

/// Every misuse of the write helpers panics with a message that names it, before or
/// instead of a wrong write: offsets that decrease (inside a task and at a task
/// boundary, flat and segmented, checked before any call), offsets beyond the data,
/// columns or pieces of different lengths, a bucket out of range, an output shorter or
/// longer than the items sent, and a block that sends other items in its second pass.
#[test]
fn every_misuse_of_the_write_helpers_panics_with_its_message() {
    type Misuse = Box<dyn FnOnce()>;
    let cases: Vec<(&str, Misuse)> = vec![
        (
            "offsets[2] = 3 is below the offset before it",
            Box::new(|| {
                let mut data = [0_u8; 10];
                for_each_range_mut(&mut data[..], &[0_usize, 6, 3, 8], grain(64), |_, _| {});
            }),
        ),
        (
            "below the offset before it",
            Box::new(|| {
                let mut data = [0_u8; 10];
                let offsets = [0_usize, 2, 9, 4, 5, 8];
                for_each_range_mut(&mut data[..], &offsets, grain(2), |_, _| {});
            }),
        ),
        (
            "do not lie within data",
            Box::new(|| {
                let mut data = [0_u8; 10];
                for_each_range_mut(&mut data[..], &[2_u64, 11], grain(1), |_, _| {});
            }),
        ),
        (
            "columns of different lengths",
            Box::new(|| {
                let (mut a, mut b) = ([0_u8; 4], [0_u8; 5]);
                for_each_range_mut((&mut a[..], &mut b[..]), &[0_usize, 4], grain(1), |_, _| {});
            }),
        ),
        (
            "offsets decrease",
            Box::new(|| {
                let memory = Memory::unlimited();
                let mut vec = SegVec::new(&memory, "x");
                vec.try_resize(10, 0_u8).unwrap();
                let _ = vec.for_each_range_mut(&[0_usize, 6, 3, 8], grain(1), |_, _| {
                    panic!("called before the offsets were checked")
                });
            }),
        ),
        (
            "pieces of different total lengths",
            Box::new(|| {
                let (mut a, mut b) = ([0_u8; 5], [0_u8; 4]);
                let (x, y) = a.split_at_mut(2);
                let _ = zip_pieces([x, y], [&mut b[..]]).count();
            }),
        ),
        (
            "pieces of different total lengths",
            Box::new(|| {
                let (mut a, mut b) = ([0_u8; 2], [0_u8; 3]);
                let (x, y) = b.split_at_mut(2);
                let _ = zip_pieces([&mut a[..]], [x, y]).count();
            }),
        ),
        (
            "bucket 3 is not below 3",
            Box::new(|| {
                scatter_bytes(4, 3, 4, |i| i);
            }),
        ),
        (
            "fewer rows than the items sent",
            Box::new(|| {
                scatter_bytes(5, 1, 4, |_| 0);
            }),
        ),
        (
            "more rows than the items sent",
            Box::new(|| {
                scatter_bytes(3, 1, 4, |_| 0);
            }),
        ),
        (
            "more items to bucket 1",
            Box::new(|| {
                let calls = AtomicU64::new(0);
                scatter_bytes(2, 2, 2, |i| {
                    let second_pass = calls.fetch_add(1, Ordering::Relaxed) >= 2;
                    usize::from(i == 0 && second_pass)
                });
            }),
        ),
        (
            "sent fewer items than in the first pass",
            Box::new(|| {
                let calls = AtomicU64::new(0);
                let mut out = [0_u8; 2];
                let emit = |_: usize, sink: &mut Sink<'_, &mut [u8]>| {
                    let first_pass = calls.fetch_add(1, Ordering::Relaxed) == 0;
                    for _ in 0..if first_pass { 2 } else { 1 } {
                        sink.push(0, 0);
                    }
                    Ok::<_, MemoryError>(())
                };
                let _ = scatter(&Memory::unlimited(), "x", 1, grain(1), emit, [&mut out[..]]);
            }),
        ),
    ];
    for (expected, misuse) in cases {
        let payload = std::panic::catch_unwind(AssertUnwindSafe(misuse))
            .expect_err(&format!("no panic, expected one with {expected:?}"));
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(ToString::to_string))
            .unwrap_or_default();
        assert!(
            message.contains(expected),
            "{message:?} does not say {expected:?}"
        );
    }
}

/// A range that crosses a segment end is copied into scratch reserved first: when
/// the budget has no room for it, nothing is called. A range that ends or starts at a
/// segment end does not cross it and needs no scratch.
#[test]
fn crossing_ranges_reserve_their_scratch_first() {
    // Range 1 is 6..11: five rows across the end of the first segment.
    let offsets = [0_usize, 6, 11, 16];
    for room in [39, 40] {
        let budget = Arc::new(Budget::new(16 * 8 + room));
        let memory = Memory::from(Arc::clone(&budget));
        let mut vec = SegVec::<u64>::with_segment_bits(&memory, "lists", 3);
        vec.try_resize(16, 0).unwrap();
        let result = vec.for_each_range_mut(&offsets, grain(1), |i, r| {
            assert!(room == 40, "called without room for the scratch");
            r.fill(to_u64(i));
        });
        if room == 39 {
            let refused = InsufficientBudget::new("lists", 40, 39);
            assert_eq!(result, Err(MemoryError::Budget(refused)));
            assert!(vec.iter().all(|&x| x == 0));
        } else {
            assert_eq!(result, Ok(()));
            let expected = [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2];
            assert!(vec.iter().eq(expected.iter()));
            assert_eq!(budget.peak(), 16 * 8 + 40);
        }
    }
    let (budget, memory) = support::budget(16 * 8);
    let mut vec = SegVec::<u64>::with_segment_bits(&memory, "lists", 3);
    vec.try_resize(16, 0).unwrap();
    vec.for_each_range_mut(&[0_usize, 5, 8, 13, 16], grain(1), |i, r| {
        r.fill(to_u64(i));
    })
    .unwrap();
    let expected = [0, 0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3];
    assert!(vec.iter().eq(expected.iter()));
    assert_eq!(budget.peak(), 16 * 8);
}

/// A list longer than a segment can never be one slice: refused before any call.
#[test]
fn a_range_longer_than_a_segment_is_refused() {
    let memory = Memory::unlimited();
    let mut vec = SegVec::<u32>::with_segment_bits(&memory, "targets", 2);
    vec.try_resize(12, 0).unwrap();
    let result = vec.for_each_range_mut(&[0_usize, 1, 6, 12], grain(1), |_, _| {
        panic!("called although a range is longer than a segment")
    });
    let refused = MemoryError::AllocationFailed {
        purpose: "targets",
        bytes: 6 * 4,
    };
    assert_eq!(result, Err(refused));
}

/// Items with a bucket and a value that records where they came from; one case in
/// three puts most items in bucket 0.
fn items(seed: u64, len: usize, buckets: usize) -> Vec<(usize, u64)> {
    let mut rng = Rng::new(seed);
    let skewed = rng.below(3) == 0;
    (0..len)
        .map(|i| {
            let bucket = if skewed && rng.below(4) > 0 {
                0
            } else {
                rng.below(buckets)
            };
            (bucket, to_u64(i) * 3 + 7)
        })
        .collect()
}

/// The stable counting sort, one bucket at a time: values, their item indices, and
/// the bucket offsets.
fn scattered(items: &[(usize, u64)], buckets: usize) -> (Vec<u64>, Vec<u32>, Vec<usize>) {
    let (mut values, mut indices, mut offsets) = (Vec::new(), Vec::new(), vec![0]);
    for b in 0..buckets {
        for (i, item) in items.iter().enumerate().filter(|(_, item)| item.0 == b) {
            values.push(item.1);
            indices.push(to_u32(i));
        }
        offsets.push(values.len());
    }
    (values, indices, offsets)
}

/// `scatter` with blocks of `g` items, sending only the buckets of `wave`, numbered
/// from its start.
fn scatter_wave<D: Columns>(
    items: &[(usize, u64)],
    buckets: Range<usize>,
    g: usize,
    value: impl Fn(usize, u64) -> D::Item + Send + Sync,
    out: impl IntoIterator<Item = D>,
) -> Vec<usize> {
    let blocks = items.len().div_ceil(g);
    let width = grain(buckets.len().max(1));
    let emit = |block: usize, sink: &mut Sink<'_, D>| {
        for (i, &(bucket, v)) in items.iter().enumerate().skip(block * g).take(g) {
            if buckets.contains(&bucket) {
                sink.push(bucket - buckets.start, value(i, v));
            }
        }
        Ok::<_, MemoryError>(())
    };
    scatter(&Memory::unlimited(), "s", blocks, width, emit, out).unwrap()
}

/// `scatter` into one and two columns, flat and segmented, and of a wave into the
/// middle of a segmented array; returns the flat output.
fn scattered_by_facade(
    items: &[(usize, u64)],
    b: usize,
    g: usize,
    bits: &[u32],
) -> (Vec<u64>, Vec<u32>) {
    let (values, indices, offsets) = scattered(items, b);
    let len = items.len();
    let mut one = vec![0_u64; len];
    assert_eq!(
        scatter_wave(items, 0..b, g, |_, v| v, [&mut one[..]]),
        offsets
    );
    let mut two = (vec![0_u64; len], vec![0_u32; len]);
    let pair = (&mut two.0[..], &mut two.1[..]);
    let both = |i, v| (v, to_u32(i));
    assert_eq!(scatter_wave(items, 0..b, g, both, [pair]), offsets);
    assert_eq!((&one, &two.0, &two.1), (&values, &values, &indices));
    let memory = Memory::unlimited();
    for &bits in bits {
        let mut first = SegVec::<u64>::with_segment_bits(&memory, "out", bits);
        let mut second = SegVec::<u32>::with_segment_bits(&memory, "out", bits);
        first.try_resize(len, 0).unwrap();
        second.try_resize(len, 0).unwrap();
        let mut columns = (&mut first, &mut second);
        let parts = columns.parts(0..len);
        assert_eq!(scatter_wave(items, 0..b, g, both, parts), offsets);
        assert!(first.iter().eq(values.iter()), "segments of 2^{bits}");
        assert!(second.iter().eq(indices.iter()), "segments of 2^{bits}");
        // A wave of the middle buckets: into their rows of a cleared array, and a
        // column of the wave only, cut at other places.
        first.fill(0);
        let wave = b / 3..b - b / 3;
        let rows = offsets[wave.start]..offsets[wave.end];
        let mut column = &mut first;
        let mut local = SegVec::<u32>::with_segment_bits(&memory, "out", 1);
        local.try_resize(rows.len(), 0).unwrap();
        let mut local_column = &mut local;
        let parts = zip_pieces(
            column.parts(rows.clone()),
            local_column.parts(0..rows.len()),
        );
        let got = scatter_wave(items, wave.clone(), g, both, parts);
        let expected: Vec<usize> = offsets[wave.start..=wave.end]
            .iter()
            .map(|o| o - rows.start)
            .collect();
        assert_eq!(got, expected);
        let mut model = vec![0; len];
        model[rows.clone()].copy_from_slice(&values[rows.clone()]);
        assert!(first.iter().eq(model.iter()), "wave, segments of 2^{bits}");
        assert!(
            local.iter().eq(indices[rows].iter()),
            "wave, segments of 2^{bits}"
        );
    }
    (one, two.1)
}

#[test]
fn scatter_is_a_stable_counting_sort_flat_and_segmented() {
    let mut rng = Rng::new(189);
    for case in 0..18 {
        let (len, buckets) = (rng.below(48), 1 + rng.below(9));
        let g = GRAINS[case % GRAINS.len()];
        let items = items(to_u64(case), len, buckets);
        let (values, indices, _) = scattered(&items, buckets);
        let out = scattered_by_facade(&items, buckets, g, &[0, 3]);
        assert_eq!(out, (values, indices), "case {case}");
    }
}

fn no_items(_: usize, _: &mut Sink<'_, &mut [u8]>) -> Result<(), MemoryError> {
    panic!("called before the table was reserved");
}

/// The table is reserved before `emit` is called, and the further part of a cell that
/// crosses a piece end before it is held: a budget with room for the table only refuses
/// the part, and the call gives the table back.
#[test]
fn scatter_reserves_its_table_and_the_further_parts_of_its_cells() {
    let table = |blocks: usize, buckets: usize| {
        let cell = size_of::<usize>() + size_of::<&mut [u8]>();
        let block = size_of::<Vec<(usize, &mut [u8])>>() + size_of::<(&mut [u8], &mut Vec<u8>)>();
        widen(blocks * buckets * cell + blocks * block)
    };
    let budget = Arc::new(Budget::new(100));
    let memory = Memory::from(Arc::clone(&budget));
    let mut out = [0_u8; 10];
    let refused = scatter(&memory, "parts", 5, grain(3), no_items, [&mut out[..]]);
    let expected = InsufficientBudget::new("parts", table(5, 3), 100);
    assert_eq!(refused, Err(MemoryError::Budget(expected)));
    assert_eq!((budget.used(), budget.peak()), (0, 0));

    let two_items = |_: usize, sink: &mut Sink<'_, &mut [u8]>| {
        sink.push(0, 1);
        sink.push(0, 1);
        Ok::<_, MemoryError>(())
    };
    let part = widen(size_of::<(usize, &mut [u8])>());
    for (room, expected) in [
        (part, Ok(vec![0, 2])),
        (
            part - 1,
            Err(MemoryError::Budget(InsufficientBudget::new(
                "parts",
                part,
                part - 1,
            ))),
        ),
    ] {
        let budget = Arc::new(Budget::new(table(1, 1) + room));
        let memory = Memory::from(Arc::clone(&budget));
        let pieces = out[..2].chunks_mut(1);
        let got = scatter(&memory, "parts", 1, grain(1), two_items, pieces);
        let peak = table(1, 1) + if got.is_ok() { part } else { 0 };
        assert_eq!(got, expected);
        assert_eq!((budget.used(), budget.peak()), (0, peak));
    }
}

/// The cell table must be one allocation of at most `MAX_ALLOCATION_BYTES`, also when
/// the budget has room; a table of exactly that size is the budget's to refuse.
#[test]
fn scatter_refuses_a_table_above_one_allocation() {
    let mut out = [0_u8; 0];
    let memory = Memory::unlimited();
    let refused = scatter(
        &memory,
        "parts",
        1 << 15,
        grain(1 << 14),
        no_items,
        [&mut out[..]],
    );
    let bytes = widen(1 << 29) * widen(size_of::<usize>());
    assert_eq!(
        refused,
        Err(MemoryError::AllocationFailed {
            purpose: "parts",
            bytes
        })
    );
    let cells = usize::try_from(MAX_ALLOCATION_BYTES).unwrap() / size_of::<&mut [u8]>();
    let small = Memory::from(Arc::new(Budget::new(100)));
    let refused = scatter(
        &small,
        "parts",
        16,
        grain(cells / 16),
        no_items,
        [&mut out[..]],
    );
    assert!(
        matches!(refused, Err(MemoryError::Budget(_))),
        "{refused:?}"
    );
}

fn scatter_bytes(
    items: usize,
    buckets: usize,
    out: usize,
    bucket: impl Fn(usize) -> usize + Send + Sync,
) {
    let mut out = vec![0_u8; out];
    let memory = Memory::unlimited();
    let emit = |block: usize, sink: &mut Sink<'_, &mut [u8]>| {
        for i in block * 2..items.min(block * 2 + 2) {
            sink.push(bucket(i), 0);
        }
        Ok::<_, MemoryError>(())
    };
    let blocks = items.div_ceil(2);
    let _ = scatter(&memory, "x", blocks, grain(buckets), emit, [&mut out[..]]);
}

/// An emitter that fails, in either pass, ends the call with the error of the first
/// failed block, without the checks that only a complete pass can pass.
#[test]
fn scatter_returns_the_first_error_of_the_emitter() {
    #[derive(Debug, PartialEq)]
    enum Failure {
        Block(usize),
        Memory,
    }
    impl From<MemoryError> for Failure {
        fn from(_: MemoryError) -> Self {
            Self::Memory
        }
    }
    for failing_pass in [0_u64, 1] {
        let passes: Vec<AtomicU64> = (0..6).map(|_| AtomicU64::new(0)).collect();
        let mut out = [0_u8; 6];
        let emit = |block: usize, sink: &mut Sink<'_, &mut [u8]>| {
            let pass = passes[block].fetch_add(1, Ordering::Relaxed);
            assert_eq!(sink.is_counting(), pass == 0);
            if block >= 3 && pass == failing_pass {
                // Half of the block was sent: the second pass would see too few.
                return Err(Failure::Block(block));
            }
            sink.push(block % 2, 0);
            Ok(())
        };
        let got = scatter(&Memory::unlimited(), "x", 6, grain(2), emit, [&mut out[..]]);
        assert_eq!(
            got,
            Err(Failure::Block(3)),
            "failing in pass {failing_pass}"
        );
        let calls: Vec<u64> = passes.iter().map(|p| p.load(Ordering::Relaxed)).collect();
        let expected = if failing_pass == 0 { 1 } else { 2 };
        assert!(calls.iter().all(|&c| c == expected), "{calls:?}");
    }
    // First by block order, not by time: block 0 fails after a later block failed. A
    // thread runs its blocks one after the other, so once a thread starts its second
    // block, the error of its first is recorded. Three threads run the other blocks
    // while block 0 waits: the pool cuts the 16 blocks into at least two parts.
    #[cfg(feature = "parallel")]
    {
        thread_local! {
            static STARTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let second = std::sync::atomic::AtomicBool::new(false);
        let mut out = [0_u8; 0];
        let emit = |block: usize, _: &mut Sink<'_, &mut [u8]>| {
            if block == 0 {
                while !second.load(Ordering::Acquire) {
                    std::hint::spin_loop();
                }
            } else if STARTED.with(|n| n.replace(n.get() + 1)) == 1 {
                second.store(true, Ordering::Release);
            }
            Err(Failure::Block(block))
        };
        let got = with_threads(grain(4), || {
            scatter(
                &Memory::unlimited(),
                "x",
                16,
                grain(1),
                emit,
                [&mut out[..]],
            )
        });
        assert_eq!(got.unwrap(), Err(Failure::Block(0)));
    }
}

/// Each write helper gives the same bytes at 1, 3 and 8 threads, flat and segmented,
/// equal to the sequential model.
#[cfg(feature = "parallel")]
#[test]
fn writes_do_not_depend_on_the_thread_count() {
    let mut rng = Rng::new(3);
    let len = 96;
    let mut offsets: Vec<usize> = (0..24).map(|_| rng.below(len + 1)).collect();
    offsets.sort_unstable();
    // Every range fits a segment of 2^5 rows, and some cross a segment end.
    assert!(offsets.windows(2).all(|w| w[1] - w[0] <= 32));
    assert!(
        offsets
            .windows(2)
            .any(|w| w[1] > w[0] && w[0] / 32 < (w[1] - 1) / 32)
    );
    let items = items(8, len, 7);
    let mut results = Vec::new();
    for threads in [1, 3, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        results.push(pool.install(|| {
            assert_eq!(rayon::current_num_threads(), threads);
            let ranges = ranged(len, &offsets, 4, &[5]);
            (ranges, scattered_by_facade(&items, 7, 16, &[2]))
        }));
    }
    let (values, indices, _) = scattered(&items, 7);
    assert_eq!(results[0], (marked(len, &offsets), (values, indices)));
    assert!(results.iter().all(|result| *result == results[0]));
}
